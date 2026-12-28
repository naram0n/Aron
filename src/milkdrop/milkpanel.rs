//! MilkPanel: a window to tweak the playing preset, edit playlists and change settings.ini.

use crate::milkdrop::edit::EFFECTS;
use crate::milkdrop::panel::{Colours, DARK, LIGHT, draw};
use crate::milkdrop::playlist::{self, Move};
use crate::milkdrop::{Saved, pattern, with_show};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::GetCapture;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

// Missing from the windows crate.
const SS_NOPREFIX: u32 = 0x80;
const SS_NOTIFY: u32 = 0x100;
const TBM_GETPOS: u32 = WM_USER;

const EFFECT: u8 = 0;
const WAVE: u8 = 1;
const LIST: u8 = 2;
/// The four option pages: settings, graphics, presets, transitions.
const OPT: u8 = 3;
/// Shown on both preset pages, on all option pages, and always.
const EDITING: u8 = 10;
const OPTIONS: u8 = 11;
const ALWAYS: u8 = 12;

const SIZE: (i32, i32) = (800, 650);
const TICKS: f64 = 1000.0;
const WAVES: [&str; 16] = [
    "0  Circle", "1  Spiral", "2  Knot", "3  Knot, by volume", "4  Script", "5  Burst", "6  Line",
    "7  Double line", "8  Spectrum", "9  Cross", "10  Flower 3", "11  Flower 4", "12  Flower 5",
    "13  Flower 6", "14  Flower 7", "15  Flower 8",
];

struct Slider {
    /// The preset file's key, or a name starting with `*` for values kept in the shader.
    key: &'static str,
    page: u8,
    at: (i32, i32),
    label: &'static str,
    range: (f64, f64),
    help: &'static str,
}

const fn slider(
    key: &'static str, page: u8, x: i32, y: i32, label: &'static str, lo: f64, hi: f64, help: &'static str,
) -> Slider {
    Slider { key, page, at: (x, y), label, range: (lo, hi), help }
}

const SLIDERS: [Slider; 18] = [
    slider("*bright", EFFECT, 10, 90, "Brightness", 0.0, 3.0, "Multiplies the final picture. 1 leaves it as it is."),
    slider("*red", EFFECT, 10, 130, "Red", -1.5, 1.5, "Adds red to the final picture, or removes it below 0."),
    slider("*green", EFFECT, 10, 170, "Green", -1.5, 1.5, "Adds green to the final picture, or removes it below 0."),
    slider("*blue", EFFECT, 10, 210, "Blue", -1.5, 1.5, "Adds blue to the final picture, or removes it below 0."),
    slider("zoom", EFFECT, 410, 90, "Zoom", 0.8, 1.2, "Motion: below 1 moves outwards, above 1 inwards. A preset's own equations may override it."),
    slider("rot", EFFECT, 410, 130, "Rotation", -0.2, 0.2, "Motion: how fast the picture turns. A preset's own equations may override it."),
    slider("warp", EFFECT, 410, 170, "Warp", 0.0, 10.0, "Motion: 0 is none, 1 is normal, 2 and more is strong."),
    slider("fWaveScale", WAVE, 410, 60, "Size", 0.0, 10.0, "Size of the wave. Between 0.5 and 2 usually looks best."),
    slider("fWaveSmoothing", WAVE, 410, 95, "Smoothing", 0.0, 0.9, "0 shows the raw sound, 0.9 a very smooth line."),
    slider("fWaveParam", WAVE, 410, 130, "Angle", -1.0, 1.0, "Changes the angle or size, depending on the kind of wave."),
    slider("wave_x", WAVE, 410, 165, "Position x", 0.0, 1.0, "0 is the left edge, 1 the right edge."),
    slider("wave_y", WAVE, 410, 200, "Position y", 0.0, 1.0, "0 is the bottom edge, 1 the top edge."),
    slider("wave_r", WAVE, 410, 235, "Red", 0.0, 1.0, "Amount of red in the wave."),
    slider("wave_g", WAVE, 410, 270, "Green", 0.0, 1.0, "Amount of green in the wave."),
    slider("wave_b", WAVE, 410, 305, "Blue", 0.0, 1.0, "Amount of blue in the wave."),
    slider("fWaveAlpha", WAVE, 410, 340, "Opacity", 0.0, 1.0, "0 makes the wave invisible."),
    slider("fModWaveAlphaStart", WAVE, 410, 440, "Hidden at", 0.0, 2.0, "With 'Opacity follows volume': the loudness at which the wave is invisible. 1 is normal."),
    slider("fModWaveAlphaEnd", WAVE, 410, 475, "Solid at", 0.0, 2.0, "With 'Opacity follows volume': the loudness at which the wave is solid. 1 is normal."),
];
const SWITCHES: [(&str, i32, i32, &str, &str); 5] = [
    ("bWaveDots", 10, 330, "Dots", "Draws dots instead of a line."),
    ("bWaveThick", 200, 330, "Thick", "Draws the wave twice as thick."),
    ("bAdditiveWaves", 10, 365, "Additive", "Adds the wave's color to the picture, towards white."),
    ("bMaximizeWaveColor", 200, 365, "Full color", "Scales the color up until red, green or blue is at its maximum."),
    ("bModWaveAlphaByVolume", 410, 400, "Opacity follows volume", "Makes the wave fade with the loudness of the music."),
];

enum Field {
    /// On writes 1; `true` means the switch is worded the other way round.
    Check(bool),
    Combo(&'static [(&'static str, &'static str)]),
    Seconds,
    /// A path, with a button that picks this kind of file.
    File(Kind),
    Text,
}

struct Opt {
    key: &'static str,
    page: u8,
    at: (i32, i32),
    label: &'static str,
    default: &'static str,
    field: Field,
    help: &'static str,
}

const fn opt(
    key: &'static str, page: u8, x: i32, y: i32, label: &'static str, default: &'static str, field: Field, help: &'static str,
) -> Opt {
    Opt { key, page, at: (x, y), label, default, field, help }
}

const NEXT_START: &str = "Used the next time the program starts.";
const OPTS: [Opt; 26] = [
    opt("Fullscreen", OPT, 10, 110, "Start in", "0", Field::Combo(&[("Window", "0"), ("Fullscreen", "1")]), NEXT_START),
    opt("ScreenNumber", OPT, 10, 150, "Screen number", "1", Field::Combo(&[("1", "1"), ("2", "2"), ("3", "3"), ("4", "4")]), "The screen to open on. Used the next time the program starts."),
    opt("*top", OPT, 10, 190, "Always on top", "auto", Field::Combo(&[("Only in fullscreen", "auto"), ("Always", "on"), ("Never", "off")]), "Whether the picture stays above other windows."),
    opt("AutoHardCutMode", OPT, 10, 230, "Hard cut mode", "0", Field::Combo(&[
        ("0  Off", "0"), ("1  Bass, every 0.2 s", "1"), ("2  Treble, every 0.5 s", "2"), ("3  Treble, every 1 s", "3"),
        ("4  Treble, every 3 s", "4"), ("5  Treble, every 5 s", "5"), ("6  Same as 1", "6"),
    ]), "Changes effects on loud beats, at most this often. Mode 4 always reacts to very loud treble."),
    opt("DisableESCtoExitFS", OPT, 410, 110, "Esc leaves fullscreen", "0", Field::Check(true), "Whether Esc can leave fullscreen."),
    opt("ProtectFullscreen", OPT, 410, 145, "Protect fullscreen", "0", Field::Check(false), "Only Alt+Enter enters or leaves fullscreen, so you cannot do it by accident."),
    opt("HideInTaskbar", OPT, 410, 180, "Hide in the taskbar", "0", Field::Check(false), NEXT_START),
    opt("ShowMouse", OPT, 410, 215, "Keep mouse pointer in fullscreen", "0", Field::Check(false), "Otherwise the pointer hides after three seconds."),
    opt("LaunchFilePath", OPT, 10, 310, "Launch another program or file", "", Field::File(Kind::Any), "For example your music player."),
    opt("LaunchFileParam", OPT, 10, 375, "Its command line (optional)", "", Field::Text, "Passed to the program above."),
    opt("LaunchFileStart", OPT, 10, 440, "Launch it at the start", "0", Field::Check(false), "Launches the file whenever this program starts."),
    opt("LaunchFileKey", OPT, 270, 440, "Launch it with the T key", "0", Field::Check(false), "Launches the file when you press T."),
    opt("MeshSize", OPT + 1, 10, 110, "Mesh size", "64", Field::Combo(&[
        ("32", "32"), ("48", "48"), ("64", "64"), ("80", "80"), ("96", "96"), ("128", "128"), ("160", "160"), ("192", "192"),
    ]), "Larger is sharper but needs much more processor time. Used the next time the program starts."),
    opt("MaxFPS", OPT + 1, 10, 150, "Most frames per second", "0", Field::Combo(&[
        ("30", "30"), ("60", "60"), ("75", "75"), ("90", "90"), ("100", "100"), ("120", "120"), ("144", "144"), ("165", "165"),
        ("180", "180"), ("200", "200"), ("240", "240"), ("280", "280"), ("360", "360"), ("480", "480"), ("Unlimited", "0"),
    ]), "Never more than your screen can show. A few presets look best at 60."),
    opt("ShowFPS", OPT + 1, 410, 110, "Show frames per second (F5)", "0", Field::Check(false), "Shows the speed in the top right corner."),
    opt("PresetLockOnAtStartup", OPT + 2, 10, 110, "Loop the first effect", "0", Field::Check(false), NEXT_START),
    opt("ShowPresetName", OPT + 2, 10, 145, "Show the effect's name (F4)", "0", Field::Check(false), "Shows the name in the top right corner."),
    opt("SequentialPresetOrder", OPT + 2, 10, 180, "Play in order (R)", "0", Field::Check(false), "Plays effects from A to Z, or in the order of the playlist."),
    opt("NoRepeatPreset", OPT + 2, 10, 215, "Show each effect once", "0", Field::Check(false), "In random order, no effect comes back until all were shown."),
    opt("FilterMilkFiles", OPT + 2, 410, 200, "Use", "1", Field::Combo(&[("All presets", "1"), (".milk2 only", "2"), (".milk only", "3")]), NEXT_START),
    opt("TimeBetweenPresets", OPT + 2, 410, 110, "Seconds per effect", "16.0", Field::Seconds, "How long an effect plays before the next one, unless it is looping."),
    opt("TimeBetweenPresetsRand", OPT + 2, 410, 150, "Extra random seconds", "10.0", Field::Seconds, "Up to this much is added to the time above."),
    opt("StartPreset", OPT + 2, 10, 280, "Start with this preset (empty: a random one)", "", Field::File(Kind::Preset), NEXT_START),
    opt("StartPlaylist", OPT + 2, 10, 345, "Start with this playlist (empty: all presets)", "", Field::File(Kind::Playlist), NEXT_START),
    opt("BlendTimeAuto", OPT + 3, 10, 110, "Automatic change, seconds", "2.7", Field::Seconds, "How long the blend takes when an effect changes by itself."),
    opt("BlendTimeUser", OPT + 3, 10, 150, "Your change, seconds", "1.7", Field::Seconds, "How long the blend takes when you press Space."),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Any,
    Preset,
    Playlist,
    SavePlaylist,
    Folder,
}

struct Ctl {
    name: String,
    hwnd: HWND,
    page: u8,
    rect: [i32; 4],
    help: &'static str,
}

struct Panel {
    hwnd: HWND,
    root: PathBuf,
    ctls: Vec<Ctl>,
    font: HFONT,
    page: u8,
    /// What happens to the file on Save: ask, new copy, overwrite.
    save_mode: usize,
    list: Vec<String>,
    /// playlist.dat could not be read, so it must not be overwritten.
    list_blocked: bool,
    /// Presets of an added folder, once the search is done.
    found: Option<Receiver<std::io::Result<Vec<PathBuf>>>>,
    list_filter: usize,
    subfolders: bool,
    sort: bool,
    /// The edit count of the preset the controls currently show.
    seen: u64,
    looping: bool,
    status: Option<(String, Instant)>,
    hot: HWND,
}

thread_local!(static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) });
static IS_DARK: AtomicBool = AtomicBool::new(true);

fn colours() -> &'static Colours {
    if IS_DARK.load(Relaxed) { &DARK } else { &LIGHT }
}

/// `None` while closed, or while a message arrives in the middle of another call.
fn with_panel<T>(f: impl FnOnce(&mut Panel) -> T) -> Option<T> {
    PANEL.with(|p| p.try_borrow_mut().ok()?.as_mut().map(f))
}

fn send(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(LPARAM(lp))) }.0
}

fn text(hwnd: HWND) -> String {
    let mut buf = vec![0u16; unsafe { GetWindowTextLengthW(hwnd) } as usize + 1];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn set_text(hwnd: HWND, new: &str) {
    if text(hwnd) != new {
        unsafe {
            let _ = SetWindowTextW(hwnd, &HSTRING::from(new));
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
    }
}

fn checked(on: bool, label: &str) -> String {
    format!("{} {label}\t", if on { '☑' } else { '☐' })
}

/// Opens the window, or closes it if it is open.
pub fn toggle(main: HWND) -> Result<(), String> {
    if let Some(hwnd) = with_panel(|p| p.hwnd) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return Ok(());
    }
    let Some((root, dark)) = with_show(|s| (s.root.clone(), s.settings.num("milkpanel.darkmode", 1.0) != 0.0)) else {
        return Ok(());
    };
    IS_DARK.store(dark, Relaxed);
    let panel = unsafe { Panel::create(main, root) }.map_err(|e| e.to_string())?;
    let hwnd = panel.hwnd;
    PANEL.set(Some(panel));
    with_panel(|p| {
        p.load_options();
        p.load_list();
        p.theme();
        p.show_page(EFFECT);
        p.layout();
    });
    unsafe {
        SetTimer(Some(hwnd), 1, 100, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    Ok(())
}

/// Also true while the panel is in use further up the stack.
pub fn is_open() -> bool {
    PANEL.with(|p| p.try_borrow().map_or(true, |p| p.is_some()))
}

/// Tab, arrow keys and typing inside the window. Returns whether the message was for it.
pub fn dialog_message(msg: &MSG) -> bool {
    let Some(hwnd) = with_panel(|p| p.hwnd) else { return false };
    unsafe { IsDialogMessageW(hwnd, msg) }.as_bool()
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // Esc.
            WM_COMMAND if wp.0 & 0xffff == IDCANCEL.0 as usize => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_COMMAND => {
                command(hwnd, wp.0 & 0xffff, (wp.0 >> 16) as u32);
                return LRESULT(0);
            }
            WM_HSCROLL => {
                let done = (wp.0 & 0xffff) as u32 != TB_THUMBTRACK;
                with_panel(|p| p.slide(HWND(lp.0 as _), done));
                return LRESULT(0);
            }
            WM_TIMER => _ = with_panel(Panel::tick),
            WM_DRAWITEM => {
                draw(&*(lp.0 as *const DRAWITEMSTRUCT), colours());
                return LRESULT(1);
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN | WM_ERASEBKGND => {
                let c = colours();
                let dc = HDC(wp.0 as _);
                let back = if matches!(msg, WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX) { c.field } else { c.back };
                SetTextColor(dc, COLORREF(c.text));
                SetBkColor(dc, COLORREF(back));
                SetDCBrushColor(dc, COLORREF(back));
                let brush = GetStockObject(DC_BRUSH);
                if msg == WM_ERASEBKGND {
                    let mut r = RECT::default();
                    let _ = GetClientRect(hwnd, &mut r);
                    FillRect(dc, &r, HBRUSH(brush.0));
                    return LRESULT(1);
                }
                return LRESULT(brush.0 as isize);
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER);
                with_panel(|p| p.layout());
                return LRESULT(0);
            }
            WM_DESTROY => {
                if let Some(p) = PANEL.with(|p| p.try_borrow_mut().ok()?.take()) {
                    let _ = DeleteObject(p.font.into());
                }
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

impl Panel {
    unsafe fn create(main: HWND, root: PathBuf) -> windows::core::Result<Self> {
        unsafe {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES | ICC_STANDARD_CLASSES,
            };
            let _ = InitCommonControlsEx(&icc);
            let instance = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: w!("milkdrop-rs-milkpanel"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
            // Owned by the main window, so it stays above it, even in fullscreen.
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT, class.lpszClassName, w!("MilkPanel"), style, 0, 0, 0, 0, Some(main), None,
                Some(instance.into()), None,
            )?;
            let mut p = Panel {
                hwnd,
                root,
                ctls: vec![],
                font: HFONT::default(),
                page: 0,
                save_mode: 0,
                list: vec![],
                list_blocked: false,
                found: None,
                list_filter: 0,
                subfolders: false,
                sort: true,
                seen: u64::MAX,
                looping: false,
                status: None,
                hot: HWND::default(),
            };
            p.fill()?;
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut m);
            // Move first: the scale depends on the monitor the window is on.
            let area = m.rcWork;
            let _ = SetWindowPos(hwnd, None, area.left, area.top, 0, 0, SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE);
            let k = p.scale();
            let mut r = RECT { left: 0, top: 0, right: (SIZE.0 as f32 * k) as i32, bottom: (SIZE.1 as f32 * k) as i32 };
            let _ = AdjustWindowRectExForDpi(&mut r, style, false, WS_EX_CONTROLPARENT, GetDpiForWindow(hwnd));
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = ((area.left + area.right - w) / 2, (area.top + area.bottom - h) / 2);
            let _ = SetWindowPos(hwnd, None, x, y.max(area.top), w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            Ok(p)
        }
    }

    /// The monitor's DPI, or less if the window would not fit on the screen.
    fn scale(&self) -> f32 {
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
            let height = (m.rcWork.bottom - m.rcWork.top).max(1) as f32;
            (GetDpiForWindow(self.hwnd) as f32 / 96.0).min(height / (SIZE.1 + 50) as f32)
        }
    }

    fn add(
        &mut self, class: PCWSTR, style: u32, name: &str, label: &str, page: u8, rect: [i32; 4], help: &'static str,
    ) -> windows::core::Result<HWND> {
        let id = HMENU((self.ctls.len() + 100) as _);
        let style = WS_CHILD | WINDOW_STYLE(style);
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), class, &HSTRING::from(label), style, 0, 0, 0, 0, Some(self.hwnd), Some(id), None, None,
            )?
        };
        self.ctls.push(Ctl { name: name.into(), hwnd, page, rect, help });
        Ok(hwnd)
    }

    fn button(&mut self, name: &str, label: &str, page: u8, rect: [i32; 4], help: &'static str) -> windows::core::Result<()> {
        self.add(w!("BUTTON"), BS_OWNERDRAW as u32 | WS_TABSTOP.0, name, label, page, rect, help).map(|_| ())
    }

    fn label(&mut self, name: &str, label: &str, page: u8, rect: [i32; 4]) -> windows::core::Result<()> {
        // SS_NOTIFY lets the mouse find it, for the help line.
        self.add(w!("STATIC"), SS_NOPREFIX | SS_NOTIFY, name, label, page, rect, "").map(|_| ())
    }

    fn combo(&mut self, name: &str, page: u8, rect: [i32; 4], help: &'static str, items: &[&str]) -> windows::core::Result<()> {
        let style = CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0;
        let hwnd = self.add(w!("COMBOBOX"), style, name, "", page, rect, help)?;
        for i in items {
            send(hwnd, CB_ADDSTRING, 0, HSTRING::from(*i).as_ptr() as isize);
        }
        send(hwnd, CB_SETCURSEL, 0, 0);
        Ok(())
    }

    fn fill(&mut self) -> windows::core::Result<()> {
        for (i, t) in ["Effects", "Wave", "Playlist", "Options"].into_iter().enumerate() {
            self.button(&format!("tab{i}"), t, ALWAYS, [10 + 125 * i as i32, 10, 120, 32], "")?;
        }
        self.button("loop", "", ALWAYS, [530, 10, 150, 32], "Stays on this effect instead of moving on.")?;
        self.button("dark", "", ALWAYS, [690, 10, 100, 32], "Changes the colors of this window.")?;

        for s in &SLIDERS {
            let (x, y) = s.at;
            self.label(&format!("{}:", s.key), s.label, s.page, [x, y + 4, 150, 24])?;
            let style = TBS_HORZ | TBS_NOTICKS | WS_TABSTOP.0;
            let h = self.add(w!("msctls_trackbar32"), style, s.key, s.label, s.page, [x + 150, y, 230, 30], s.help)?;
            send(h, TBM_SETRANGEMAX, 0, TICKS as isize);
            send(h, TBM_SETPAGESIZE, 0, TICKS as isize / 20);
        }
        self.label("", "Colors of the final picture", EFFECT, [10, 60, 300, 24])?;
        self.label("", "Motion", EFFECT, [410, 60, 300, 24])?;
        self.button("reset:colours", "Reset", EFFECT, [260, 250, 130, 30], "Back to brightness 1 and no added color.")?;
        self.label("", "Effects (click again to remove)", EFFECT, [10, 300, 380, 24])?;
        for (i, e) in EFFECTS.iter().enumerate() {
            let (x, y) = (10 + 130 * (i as i32 % 3), 330 + 50 * (i as i32 / 3));
            self.button(&format!("fx{i}"), e.0, EFFECT, [x, y, 120, 40], "Adds this effect to the preset's final shader.")?;
        }
        self.label("", "Kind of wave", WAVE, [10, 60, 300, 24])?;
        for (i, name) in WAVES.iter().enumerate() {
            let (x, y) = (10 + 190 * (i as i32 / 8), 85 + 29 * (i as i32 % 8));
            self.button(&format!("wave{i}"), name, WAVE, [x, y, 180, 26], "The shape of the preset's simple wave.")?;
        }
        for (key, x, y, label, help) in SWITCHES {
            self.button(key, label, WAVE, [x, y, if x > 400 { 380 } else { 180 }, 28], help)?;
        }

        let multi = LBS_EXTENDEDSEL | LBS_NOINTEGRALHEIGHT | LBS_NOTIFY;
        self.add(
            w!("LISTBOX"), multi as u32 | WS_TABSTOP.0 | WS_VSCROLL.0 | WS_BORDER.0, "list", "", LIST, [10, 60, 480, 440],
            "Your playlist. Hold Ctrl or Shift to select several. Every change is kept in Milkdrop3\\playlist.dat.",
        )?;
        self.label("total", "", LIST, [10, 505, 480, 24])?;
        self.combo("filter", LIST, [500, 95, 135, 300], "Which presets 'Add folder' adds.", &["All presets", ".milk2 only", ".milk only"])?;
        for (name, label, x, y, w, help) in [
            ("add folder", "Add folder...", 500, 60, 290, "Adds the presets of a folder."),
            ("subfolders", "", 645, 95, 145, "Whether 'Add folder' looks into folders inside it."),
            ("sort", "", 500, 130, 290, "Whether 'Add folder' sorts by name. Otherwise .milk come first, then .milk2."),
            ("add list", "Add playlist...", 500, 165, 290, "Adds everything from a playlist file."),
            ("move:up", "Up", 500, 215, 140, "Moves the selected rows."),
            ("move:down", "Down", 650, 215, 140, "Moves the selected rows."),
            ("move:top", "To the top", 500, 250, 140, "Moves the selected rows."),
            ("move:bottom", "To the bottom", 650, 250, 140, "Moves the selected rows."),
            ("reverse", "Reverse", 500, 285, 140, "Turns the whole playlist around."),
            ("select all", "Select all", 650, 285, 140, "Selects every row."),
            ("remove", "Remove", 500, 320, 140, "Removes the selected rows from the playlist. The presets stay on disk."),
            ("clear", "Clear", 650, 320, 140, "Empties the playlist. The presets stay on disk."),
            ("refresh", "Refresh", 500, 355, 290, "Reads Milkdrop3\\playlist.dat again."),
            ("play", "Play this playlist", 500, 405, 290, "Plays only the presets in this list."),
            ("play all", "Play all presets", 500, 440, 290, "Goes back to the whole presets folder."),
        ] {
            self.button(name, label, LIST, [x, y, w, 30], help)?;
        }

        for (i, t) in ["Settings", "Graphics", "Presets", "Transitions"].into_iter().enumerate() {
            self.button(&format!("opt{i}"), t, OPTIONS, [10 + 125 * i as i32, 55, 120, 28], "")?;
        }
        self.button("defaults", "Defaults", OPTIONS, [670, 55, 120, 28], "Fills in the default options on all four pages. Nothing changes until you press Save.")?;
        for o in &OPTS {
            let (x, y) = o.at;
            match &o.field {
                Field::Check(_) => self.button(o.key, "", o.page, [x, y, if x == 10 { 250 } else { 380 }, 28], o.help)?,
                Field::Combo(items) => {
                    self.label("", o.label, o.page, [x, y + 4, 170, 24])?;
                    let names: Vec<&str> = items.iter().map(|i| i.0).collect();
                    self.combo(o.key, o.page, [x + 175, y, 200, 400], o.help, &names)?;
                }
                Field::Seconds => {
                    self.label("", o.label, o.page, [x, y + 4, 200, 24])?;
                    let style = WS_BORDER.0 | WS_TABSTOP.0;
                    self.add(w!("EDIT"), style, o.key, "", o.page, [x + 210, y, 80, 26], o.help)?;
                }
                Field::File(_) | Field::Text => {
                    self.label("", o.label, o.page, [x, y, 600, 24])?;
                    let style = WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32;
                    self.add(w!("EDIT"), style, o.key, "", o.page, [x, y + 26, 640, 26], o.help)?;
                    if matches!(o.field, Field::File(_)) {
                        self.button(&format!("pick:{}", o.key), "Browse...", o.page, [x + 650, y + 26, 130, 26], o.help)?;
                    }
                }
            }
        }
        self.button("graphics card", "Choose graphics card...", OPT + 1, [10, 200, 375, 30], "Opens the Windows settings page for this.")?;
        for (i, name) in pattern::NAMES.iter().enumerate() {
            let (x, y) = (320 + 158 * (i as i32 / 10), 110 + 38 * (i as i32 % 10));
            self.button(&format!("tr:{name}"), "", OPT + 3, [x, y, 152, 28], "Uses this pattern when effects change.")?;
        }

        for (i, (t, help)) in [
            ("Ask first", "Save asks before it overwrites the preset."),
            ("Save a new copy", "Save writes a new preset with the date and time in its name."),
            ("Overwrite", "Save overwrites the preset without asking."),
        ].into_iter().enumerate() {
            self.button(&format!("mode{i}"), t, EDITING, [10 + 165 * i as i32, 555, 160, 28], help)?;
        }
        self.button("reload", "Reload", EDITING, [670, 555, 120, 28], "Loads the preset from disk again. Your unsaved changes are lost.")?;
        self.button("save", "Save", ALWAYS, [10, 600, 120, 36], "Saves what this page shows.")?;
        self.label("status", "", ALWAYS, [145, 598, 645, 46])
    }

    fn get(&self, name: &str) -> HWND {
        self.ctls.iter().find(|c| c.name == name).map(|c| c.hwnd).unwrap_or_default()
    }

    fn say(&mut self, message: impl Into<String>) {
        self.status = Some((message.into(), Instant::now()));
    }

    fn layout(&mut self) {
        let k = self.scale();
        let px = |v: i32| (v as f32 * k) as i32;
        unsafe {
            let old = self.font;
            let mut font = LOGFONTW { lfHeight: -px(15), lfQuality: CLEARTYPE_QUALITY, ..Default::default() };
            "Segoe UI".encode_utf16().zip(&mut font.lfFaceName).for_each(|(c, f)| *f = c);
            self.font = CreateFontIndirectW(&font);
            for c in &self.ctls {
                let [x, y, w, h] = c.rect;
                send(c.hwnd, WM_SETFONT, self.font.0 as usize, 1);
                let _ = MoveWindow(c.hwnd, px(x), px(y), px(w), px(h), true);
            }
            let _ = DeleteObject(old.into());
        }
    }

    fn theme(&self) {
        let dark = IS_DARK.load(Relaxed);
        unsafe {
            let on = windows::core::BOOL::from(dark);
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
            for c in &self.ctls {
                let mut class = [0u16; 16];
                let n = GetClassNameW(c.hwnd, &mut class) as usize;
                let name = match (dark, String::from_utf16_lossy(&class[..n]).as_str()) {
                    (false, _) => w!("Explorer"),
                    (true, "ComboBox") => w!("DarkMode_CFD"),
                    (true, _) => w!("DarkMode_Explorer"),
                };
                let _ = SetWindowTheme(c.hwnd, name, None);
            }
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
        set_text(self.get("dark"), if dark { "Light" } else { "Dark" });
        let _ = unsafe { RedrawWindow(Some(self.hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN) };
    }

    fn show_page(&mut self, page: u8) {
        self.page = page;
        for c in &self.ctls {
            let on = match c.page {
                ALWAYS => true,
                OPTIONS => page >= OPT,
                EDITING => page <= WAVE,
                p => p == page,
            };
            unsafe {
                let _ = ShowWindow(c.hwnd, if on { SW_SHOWNA } else { SW_HIDE });
            }
        }
        for i in 0..4u8 {
            self.mark(&format!("tab{i}"), i == page.min(OPT));
            self.mark(&format!("opt{i}"), i + OPT == page);
        }
        self.mark_mode();
    }

    /// Highlights a button. `draw` reads the mark from the window's user data.
    fn mark(&self, name: &str, on: bool) {
        let hwnd = self.get(name);
        unsafe {
            if SetWindowLongPtrW(hwnd, GWLP_USERDATA, on as isize) != on as isize {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    fn mark_mode(&self) {
        (0..3).for_each(|i| self.mark(&format!("mode{i}"), i == self.save_mode));
    }

    // ---- the playing preset ----

    fn slide(&mut self, hwnd: HWND, done: bool) {
        let Some(s) = SLIDERS.iter().find(|s| self.get(s.key) == hwnd) else { return };
        let (lo, hi) = s.range;
        let v = lo + (hi - lo) * send(hwnd, TBM_GETPOS, 0, 0) as f64 / TICKS;
        self.show_value(s, v);
        // Shader values need a compile, so they wait until the slider is released.
        if s.key.starts_with('*') && !done {
            return;
        }
        // An untouched slider also reports its release.
        if with_show(|show| show.value(s.key)).flatten().is_none_or(|old| (old.clamp(lo, hi) - v).abs() > (hi - lo) / TICKS * 0.6) {
            with_show(|show| show.set_value(s.key, v));
        }
    }

    fn show_value(&self, s: &Slider, v: f64) {
        set_text(self.get(&format!("{}:", s.key)), &format!("{}: {v:.3}", s.label));
    }

    /// Shows the values of the playing preset.
    fn load_preset(&self) {
        with_show(|show| {
            for s in &SLIDERS {
                let v = show.value(s.key).unwrap_or(0.0);
                let (lo, hi) = s.range;
                let pos = ((v - lo) / (hi - lo) * TICKS).round().clamp(0.0, TICKS);
                send(self.get(s.key), TBM_SETPOS, 1, pos as isize);
                self.show_value(s, v);
            }
            for (key, _, _, label, _) in SWITCHES {
                set_text(self.get(key), &checked(show.value(key).unwrap_or(0.0) != 0.0, label));
            }
            let mode = show.value("nWaveMode").unwrap_or(0.0) as i32;
            (0..16).for_each(|i| self.mark(&format!("wave{i}"), i == mode.rem_euclid(16)));
            let doc = show.doc.as_ref();
            (0..9).for_each(|i| self.mark(&format!("fx{i}"), doc.is_some_and(|d| d.has_effect(i))));
            let star = if show.unsaved { "*" } else { "" };
            set_text(self.hwnd, &format!("MilkPanel - {}{star}", show.name));
        });
    }

    fn tick(&mut self) {
        let Some((edits, looping, message)) = with_show(|s| (s.edits, s.player.locked, s.message.take())) else { return };
        if let Some(m) = message {
            self.say(m);
        }
        self.folder_done();
        // Do not pull a slider out from under the mouse.
        if edits != self.seen && unsafe { GetCapture() }.is_invalid() {
            self.seen = edits;
            self.load_preset();
        }
        if looping != self.looping || text(self.get("loop")).is_empty() {
            self.looping = looping;
            set_text(self.get("loop"), &checked(looping, "Loop"));
        }
        let mut cursor = POINT::default();
        let hot = unsafe {
            let _ = GetCursorPos(&mut cursor);
            WindowFromPoint(cursor)
        };
        if hot != self.hot {
            for h in [hot, self.hot] {
                if self.ctls.iter().any(|c| c.hwnd == h) {
                    unsafe {
                        let _ = InvalidateRect(Some(h), None, false);
                    }
                }
            }
            self.hot = hot;
        }
        if self.status.as_ref().is_some_and(|s| s.1.elapsed() > Duration::from_secs(6)) {
            self.status = None;
        }
        let help = self.ctls.iter().find(|c| c.hwnd == hot).map_or("", |c| c.help);
        set_text(self.get("status"), self.status.as_ref().map_or(help, |s| &s.0));
    }

    // ---- playlist ----

    fn list_file(&self) -> PathBuf {
        self.root.join("Milkdrop3").join("playlist.dat")
    }

    fn load_list(&mut self) {
        let result = playlist::read(&self.list_file());
        self.list_blocked = result.as_ref().is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound);
        if let (true, Err(e)) = (self.list_blocked, &result) {
            self.say(format!("Could not read playlist.dat, press Refresh to try again: {e}"));
        }
        self.list = result.unwrap_or_default();
        self.show_list(&[]);
    }

    fn show_list(&self, selected: &[usize]) {
        let h = self.get("list");
        send(h, WM_SETREDRAW, 0, 0);
        send(h, LB_RESETCONTENT, 0, 0);
        for l in &self.list {
            let name = l.rsplit(['\\', '/']).next().unwrap_or(l);
            send(h, LB_ADDSTRING, 0, HSTRING::from(name).as_ptr() as isize);
        }
        for &i in selected {
            send(h, LB_SETSEL, 1, i as isize);
        }
        send(h, WM_SETREDRAW, 1, 0);
        unsafe {
            let _ = InvalidateRect(Some(h), None, true);
        }
        set_text(self.get("total"), &format!("Presets: {}", self.list.len()));
        set_text(self.get("subfolders"), &checked(self.subfolders, "Subfolders"));
        set_text(self.get("sort"), &checked(self.sort, "Sort by name"));
    }

    fn selection(&self) -> Vec<usize> {
        (0..self.list.len()).filter(|&i| send(self.get("list"), LB_GETSEL, i, 0) > 0).collect()
    }

    /// Stores the changed list and shows it.
    fn keep_list(&mut self, selected: &[usize]) {
        if self.list_blocked {
            // Try again; the change just made was to a list that is not the real one.
            self.load_list();
            if !self.list_blocked {
                self.say("The playlist could be read again. Please repeat your change.");
            }
            return;
        }
        if let Err(e) = playlist::write(&self.list_file(), &self.list) {
            self.say(e);
        }
        self.show_list(selected);
    }

    fn add_folder(&mut self, dir: &Path) {
        if self.found.is_some() {
            return self.say("Still searching the last folder.");
        }
        // A large folder takes a while, and this thread draws the picture.
        let (tx, rx) = channel();
        let (dir, filter, subfolders, sort) =
            (dir.to_path_buf(), self.list_filter as i32 + 1, self.subfolders, self.sort);
        std::thread::spawn(move || {
            let mut result = playlist::scan(&dir, filter, subfolders);
            if let Ok(found) = &mut result {
                found.sort_by_key(|p| {
                    let name = p.file_name().unwrap_or_default().to_ascii_lowercase();
                    (!sort && !playlist::wanted(p, 3), name)
                });
            }
            let _ = tx.send(result);
        });
        self.found = Some(rx);
        self.say("Searching...");
    }

    fn folder_done(&mut self) {
        let Some(result) = self.found.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.found = None;
        match result {
            Ok(found) => {
                self.list.extend(found.iter().map(|p| playlist::entry(&self.root, p)));
                self.say(format!("{} presets added.", found.len()));
                self.keep_list(&[]);
            }
            Err(e) => self.say(e.to_string()),
        }
    }

    fn add_list(&mut self, path: &Path) {
        match playlist::read(path) {
            Ok(more) => {
                self.say(format!("{} presets added.", more.len()));
                self.list.extend(more);
                self.keep_list(&[]);
            }
            Err(e) => self.say(e.to_string()),
        }
    }

    // ---- options ----

    fn show_option(&self, o: &Opt, value: &str) {
        let h = self.get(o.key);
        match &o.field {
            Field::Check(inverted) => {
                let on = value.parse::<f64>().is_ok_and(|v| v != 0.0);
                set_text(h, &checked(on != *inverted, o.label));
            }
            Field::Combo(items) => {
                let i = items.iter().position(|i| i.1 == value).or(items.iter().position(|i| i.1 == o.default));
                send(h, CB_SETCURSEL, i.unwrap_or(0), 0);
            }
            // The original writes 0 for "no file".
            Field::File(_) => set_text(h, if value == "0" { "" } else { value }),
            Field::Seconds | Field::Text => set_text(h, value),
        }
    }

    fn load_options(&self) {
        with_show(|show| {
            for o in &OPTS {
                let value = match o.key {
                    "*top" if show.settings.on("settings.disablealwaysontop") => Some("off".into()),
                    "*top" if show.settings.on("settings.alwaysontop") => Some("on".into()),
                    key => show.settings.0.get(&format!("settings.{}", key.to_ascii_lowercase())).cloned(),
                };
                self.show_option(o, value.as_deref().unwrap_or(o.default));
            }
            for name in pattern::NAMES {
                self.show_transition(name, show.settings.on(&format!("transitions.{name}")));
            }
        });
    }

    fn show_transition(&self, name: &str, on: bool) {
        set_text(self.get(&format!("tr:{name}")), &checked(on, name));
    }

    fn is_checked(&self, name: &str) -> bool {
        text(self.get(name)).starts_with('☑')
    }

    fn flip(&self, name: &str) {
        let h = self.get(name);
        let label = text(h);
        let label = label.trim_end_matches('\t').get('☑'.len_utf8() + 1..).unwrap_or("").to_string();
        set_text(h, &checked(!self.is_checked(name), &label));
    }

    fn save_options(&self) -> Result<String, String> {
        let mut out: Vec<(&str, &str, String)> = vec![];
        for o in &OPTS {
            let h = self.get(o.key);
            let value = match &o.field {
                Field::Check(inverted) => ((self.is_checked(o.key) != *inverted) as u8).to_string(),
                Field::Combo(items) => {
                    let i = send(h, CB_GETCURSEL, 0, 0).clamp(0, items.len() as isize - 1);
                    items[i as usize].1.to_string()
                }
                Field::Seconds => {
                    let t = text(h).trim().replace(',', ".");
                    let v = t.parse::<f64>().ok().filter(|v| (0.0..=1000.0).contains(v));
                    v.map(|_| t).ok_or_else(|| format!("'{}' needs a number from 0 to 1000. Nothing was saved.", o.label))?
                }
                Field::File(kind) => {
                    let t = text(h).trim().trim_matches('"').to_string();
                    if !t.is_empty() && !self.root.join(&t).exists() {
                        return Err(format!("This file does not exist: {t}. Nothing was saved."));
                    }
                    if t.is_empty() && *kind == Kind::Playlist { "0".into() } else { t }
                }
                Field::Text => text(h).trim().to_string(),
            };
            if o.key == "*top" {
                out.push(("settings", "AlwaysOnTop", ((value == "on") as u8).to_string()));
                out.push(("settings", "DisableAlwaysOnTop", ((value == "off") as u8).to_string()));
            } else {
                out.push(("settings", o.key, value));
            }
        }
        for name in pattern::NAMES {
            out.push(("transitions", name, (self.is_checked(&format!("tr:{name}")) as u8).to_string()));
        }
        with_show(|show| {
            let mut changed = vec![];
            for (section, key, value) in &out {
                let old = show.settings.0.get(&format!("{section}.{}", key.to_ascii_lowercase()));
                if old != Some(value) {
                    // A missing switch counts as off.
                    if old.map_or("0", String::as_str) != value {
                        changed.push(*key);
                    }
                    show.settings.write(section, key, value)?;
                }
            }
            show.apply_settings(|key| changed.contains(&key));
            Ok("Options saved.".into())
        })
        .unwrap_or(Ok(String::new()))
    }
}

/// Runs a clicked control. Dialogs open here, outside `with_panel`, because the picture keeps
/// drawing and this window keeps getting messages while they are open.
fn command(hwnd: HWND, id: usize, code: u32) {
    let Some(Some(name)) = with_panel(|p| p.ctls.get(id.wrapping_sub(100)).map(|c| c.name.clone())) else { return };
    if name == "filter" && code == CBN_SELCHANGE {
        with_panel(|p| p.list_filter = send(p.get("filter"), CB_GETCURSEL, 0, 0).max(0) as usize);
    }
    if name == "list" && code == LBN_DBLCLK {
        let item = with_panel(|p| p.selection().first().map(|&i| p.root.join(&p.list[i]))).flatten();
        if let Some(Some(Err(e))) = with_show(|s| item.map(|i| s.play_file(&i))) {
            with_panel(|p| p.say(e));
        }
        return;
    }
    // Two quick clicks on an owner-drawn button arrive as a click and a double click.
    if !matches!(code, BN_CLICKED | BN_DBLCLK) || ["filter", "list"].contains(&name.as_str()) {
        return;
    }
    if let Some(o) = OPTS.iter().find(|o| o.key == name) {
        if matches!(o.field, Field::Check(_)) {
            with_panel(|p| p.flip(&name));
        }
        return;
    }
    if name.starts_with("tr:") || name == "subfolders" || name == "sort" {
        with_panel(|p| {
            p.flip(&name);
            (p.subfolders, p.sort) = (p.is_checked("subfolders"), p.is_checked("sort"));
        });
        return;
    }
    if SWITCHES.iter().any(|s| s.0 == name) {
        with_show(|s| s.set_value(&name, (s.value(&name).unwrap_or(0.0) == 0.0) as u8 as f64));
        return;
    }
    let number = |prefix: &str| name.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok());
    if let Some(i) = number("tab").or(number("opt").map(|i| i + OPT as usize)) {
        with_panel(|p| p.show_page(i as u8));
    } else if let Some(i) = number("mode") {
        with_panel(|p| {
            p.save_mode = i;
            p.mark_mode();
        });
    } else if let Some(i) = number("fx") {
        with_show(|s| s.edit_shader(|d| d.toggle_effect(i)));
    } else if let Some(i) = number("wave") {
        with_show(|s| s.set_value("nWaveMode", i as f64));
    } else if let Some(key) = name.strip_prefix("pick:") {
        let Some(Field::File(kind)) = OPTS.iter().find(|o| o.key == key).map(|o| &o.field) else { return };
        if let Some(path) = pick(hwnd, *kind) {
            with_panel(|p| set_text(p.get(key), &playlist::entry(&p.root, &path)));
        }
    } else if let Some(to) = name.strip_prefix("move:") {
        let to = match to {
            "up" => Move::Up,
            "down" => Move::Down,
            "top" => Move::Top,
            _ => Move::Bottom,
        };
        with_panel(|p| {
            let selected = p.selection();
            let now = playlist::shift(&mut p.list, &selected, to);
            p.keep_list(&now);
        });
    } else {
        match name.as_str() {
            "loop" => _ = with_show(|s| s.key(crate::milkdrop::VK_L)),
            "dark" => {
                IS_DARK.store(!IS_DARK.load(Relaxed), Relaxed);
                let value = if IS_DARK.load(Relaxed) { "1" } else { "0" };
                with_panel(|p| p.theme());
                if let Some(Err(e)) = with_show(|s| s.settings.write("milkpanel", "darkmode", value)) {
                    with_panel(|p| p.say(e));
                }
            }
            "reset:colours" => {
                with_show(|s| {
                    s.edit_shader(|d| {
                        d.reset_colors();
                    })
                });
            }
            "reload" => _ = with_show(|s| s.player.reload(false)),
            "graphics card" => unsafe {
                let page = w!("ms-settings:display-advancedgraphics");
                ShellExecuteW(Some(hwnd), w!("open"), page, None, None, SW_SHOWNORMAL);
            },
            "defaults" => {
                with_panel(|p| {
                    OPTS.iter().for_each(|o| p.show_option(o, o.default));
                    let on = ["zoom", "side", "plasma", "plasma2", "plasma3", "cercle", "snail", "triangle", "corner", "patches", "clock", "arrow", "curtain"];
                    pattern::NAMES.iter().for_each(|n| p.show_transition(n, on.contains(n)));
                    p.say("Defaults filled in. Press Save to keep them.");
                });
            }
            "save" => save(hwnd),
            "add folder" => {
                if let Some(dir) = pick(hwnd, Kind::Folder) {
                    with_panel(|p| p.add_folder(&dir));
                }
            }
            "add list" => {
                if let Some(path) = pick(hwnd, Kind::Playlist) {
                    with_panel(|p| p.add_list(&path));
                }
            }
            "reverse" => {
                with_panel(|p| {
                    p.list.reverse();
                    p.keep_list(&[]);
                });
            }
            "select all" => _ = with_panel(|p| send(p.get("list"), LB_SETSEL, 1, -1)),
            "remove" => {
                with_panel(|p| {
                    let selected = p.selection();
                    let mut i = 0..;
                    p.list.retain(|_| !selected.contains(&i.next().unwrap()));
                    p.keep_list(&[]);
                });
            }
            "clear" => {
                if ask(hwnd, "Remove every preset from the playlist? The preset files stay on disk.") {
                    with_panel(|p| {
                        p.list.clear();
                        p.keep_list(&[]);
                    });
                }
            }
            "refresh" => _ = with_panel(Panel::load_list),
            "play" => {
                let Some((root, list)) = with_panel(|p| (p.root.clone(), p.list.clone())) else { return };
                let files: Vec<_> = list.iter().map(|l| root.join(l)).filter(|f| f.is_file()).collect();
                let (n, missing) = (files.len(), list.len() - files.len());
                let ok = n > 0 && with_show(|s| s.play_list(files)).is_some();
                with_panel(|p| {
                    p.say(match (ok, missing) {
                        (false, _) => "There is nothing to play in this list.".into(),
                        (_, 0) => format!("Playing {n} presets."),
                        _ => format!("Playing {n} presets. {missing} were not found."),
                    })
                });
            }
            "play all" => {
                let result = with_show(|s| s.play_all());
                with_panel(|p| p.say(result.unwrap_or(Ok(())).err().unwrap_or("Playing all presets.".into())));
            }
            _ => {}
        }
    }
}

fn save(hwnd: HWND) {
    let Some((page, mode)) = with_panel(|p| (p.page, p.save_mode)) else { return };
    let result = match page {
        LIST => {
            let Some(path) = pick(hwnd, Kind::SavePlaylist) else { return };
            with_panel(|p| playlist::write(&path, &p.list).map(|_| "Playlist saved.".to_string()))
        }
        OPT.. => with_panel(|p| p.save_options()),
        _ => {
            if mode == 0 && !ask(hwnd, "Overwrite the preset with your changes?") {
                return;
            }
            with_show(|s| s.save_preset(if mode == 1 { Saved::NewCopy } else { Saved::Overwrite }))
        }
    };
    if let Some(r) = result {
        with_panel(|p| p.say(r.unwrap_or_else(|e| e)));
    }
}

fn ask(hwnd: HWND, question: &str) -> bool {
    unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(question), w!("MilkPanel"), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

/// Windows' own file dialog. `None` if it was cancelled.
fn pick(owner: HWND, kind: Kind) -> Option<PathBuf> {
    let root = with_panel(|p| p.root.clone())?;
    let presets = [COMDLG_FILTERSPEC { pszName: w!("Presets"), pszSpec: w!("*.milk;*.milk2") }];
    let lists = [COMDLG_FILTERSPEC { pszName: w!("Playlists"), pszSpec: w!("*.txt;*.dat") }];
    let text = [COMDLG_FILTERSPEC { pszName: w!("Playlists"), pszSpec: w!("*.txt") }];
    let all = [COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") }];
    unsafe {
        let class = if kind == Kind::SavePlaylist { &FileSaveDialog } else { &FileOpenDialog };
        let d: IFileDialog = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER).ok()?;
        let folder = match kind {
            Kind::Preset | Kind::Folder => Some("presets"),
            Kind::Playlist | Kind::SavePlaylist => Some("playlist"),
            Kind::Any => None,
        };
        if let Some(f) = folder {
            let dir = HSTRING::from(root.join("Milkdrop3").join(f).as_path());
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir, None) {
                let _ = d.SetFolder(&item);
            }
        }
        match kind {
            Kind::Folder => d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS).ok()?,
            Kind::Preset => d.SetFileTypes(&presets).ok()?,
            Kind::Playlist => d.SetFileTypes(&lists).ok()?,
            Kind::Any => d.SetFileTypes(&all).ok()?,
            Kind::SavePlaylist => {
                d.SetFileTypes(&text).ok()?;
                d.SetDefaultExtension(w!("txt")).ok()?;
            }
        }
        d.Show(Some(owner)).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as _));
        path
    }
}
