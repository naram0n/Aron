//! Everything that talks to Windows directly.

use std::{
    ffi::c_void,
    fs::File,
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, io::FromRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, PIPE_ACCESS_INBOUND, REPLACE_FILE_FLAGS, ReplaceFileW,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_TYPE_BYTE, PIPE_WAIT,
            },
            Power::{
                ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, GetSystemPowerStatus,
                SYSTEM_POWER_STATUS, SetThreadExecutionState,
            },
        },
        UI::{
            Shell::{
                DefSubclassProc, ITaskbarList3, SetWindowSubclass, THB_FLAGS, THB_ICON,
                THB_TOOLTIP, THBF_ENABLED, THBN_CLICKED, THUMBBUTTON, TaskbarList,
            },
            WindowsAndMessaging::{
                CreateIcon, GetWindowPlacement, HICON, IsWindowVisible, RegisterWindowMessageW,
                SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWNORMAL, SetWindowPlacement,
                WINDOWPLACEMENT, WM_COMMAND, WPF_RESTORETOMAXIMIZED,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Swaps `new` in for `old` in one step, keeping the creation date and permissions of `old`.
pub fn replace_file(old: &Path, new: &Path) -> Result<()> {
    let (old_w, new_w) = (wide(old), wide(new));
    unsafe {
        ReplaceFileW(
            PCWSTR(old_w.as_ptr()),
            PCWSTR(new_w.as_ptr()),
            PCWSTR::null(),
            REPLACE_FILE_FLAGS(0),
            None,
            None,
        )
    }
    .with_context(|| format!("Couldn't replace {}; another program may be using it", old.display()))
}

/// (free, total) bytes of the drive `path` is on.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let (path, mut free, mut total) = (wide(path), 0, 0);
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), Some(&mut total), None).ok()?;
    }
    Some((free, total))
}

pub fn on_battery() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == 0
}

/// Stops the display from turning off. Lasts until called with false on the same thread.
pub fn keep_awake(on: bool) {
    let more = if on { ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { Default::default() };
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | more) };
}

pub fn show_in_explorer(path: &Path) {
    // Explorer parses its own command line, so the quotes have to be exactly here.
    let _ = Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

pub fn open(path: &Path) {
    let _ = Command::new("explorer").arg(path).spawn();
}

pub fn start_with_windows(on: bool) -> Result<()> {
    let key =
        windows_registry::CURRENT_USER.create(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    // The entry from when this was called Aron.
    if key.get_string("Aron").is_ok() {
        key.remove_value("Aron")?;
    }
    if on {
        let exe = std::env::current_exe()?;
        key.set_string("Bassed", format!("\"{}\" --startup", exe.display()))?;
    } else if key.get_string("Bassed").is_ok() {
        key.remove_value("Bassed")?;
    }
    Ok(())
}

/// Where the window is when it isn't maximized, and whether it is.
pub fn window_place(window: isize) -> Option<([i32; 4], bool)> {
    let mut p =
        WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(HWND(window as *mut c_void), &mut p) }.ok()?;
    let r = p.rcNormalPosition;
    let maximized = p.showCmd == SW_SHOWMAXIMIZED.0 as u32
        || (p.showCmd == SW_SHOWMINIMIZED.0 as u32 && p.flags == WPF_RESTORETOMAXIMIZED);
    Some(([r.left, r.top, r.right, r.bottom], maximized))
}

/// Windows moves it back on screen if a monitor is gone.
pub fn place_window(window: isize, [left, top, right, bottom]: [i32; 4]) {
    let window = HWND(window as *mut c_void);
    let visible = unsafe { IsWindowVisible(window) }.as_bool();
    let place = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        showCmd: if visible { SW_SHOWNORMAL } else { SW_HIDE }.0 as u32,
        rcNormalPosition: RECT { left, top, right, bottom },
        ..Default::default()
    };
    let _ = unsafe { SetWindowPlacement(window, &place) };
}

/// Windows 11 only rounds windows without a frame when asked to.
pub fn round_corners(window: isize) {
    let round = DWMWCP_ROUND;
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(window as *mut c_void),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        )
    };
}

// ---------------------------------------------------------------- one copy at a time

fn pipe_name(dir: &Path) -> String {
    let key = crate::tags::cover_key(crate::model::path_key(dir).as_bytes());
    format!(r"\\.\pipe\bassed-{key:016x}")
}

/// Hands the files to a Bassed that is already running. False when there is none.
pub fn send_to_running(dir: &Path, files: &[PathBuf]) -> bool {
    let Ok(mut pipe) = File::options().write(true).open(pipe_name(dir)) else { return false };
    let text: Vec<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
    let _ = pipe.write_all(text.join("\n").as_bytes());
    true
}

/// Waits for later copies of Bassed and passes on the files they were opened with.
pub fn listen(dir: &Path, on_open: impl Fn(Vec<PathBuf>) + Send + 'static) {
    let name = HSTRING::from(pipe_name(dir));
    std::thread::spawn(move || {
        loop {
            // The default permissions only let this user write to it.
            let handle = unsafe {
                CreateNamedPipeW(
                    &name,
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    0,
                    1 << 16,
                    0,
                    None,
                )
            };
            if handle.is_invalid() {
                return log::warn!(
                    "Can't listen for other copies: {}",
                    std::io::Error::last_os_error()
                );
            }
            // An error here means the other side was faster than us; reading still works.
            let _ = unsafe { ConnectNamedPipe(handle, None) };
            let pipe = unsafe { File::from_raw_handle(handle.0) };
            let mut text = String::new();
            let _ = pipe.take(1 << 20).read_to_string(&mut text);
            on_open(text.lines().map(PathBuf::from).collect());
        }
    });
}

// ---------------------------------------------------------------- taskbar preview buttons

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TaskbarButton {
    Previous,
    PlayPause,
    Next,
}

type OnClick = Box<dyn Fn(TaskbarButton) + Send + Sync>;
static ON_CLICK: OnceLock<OnClick> = OnceLock::new();
static BUTTONS_READY: OnceLock<u32> = OnceLock::new();

pub struct Taskbar {
    list: ITaskbarList3,
    window: HWND,
    icons: [HICON; 4],
}

impl Taskbar {
    /// Must be called on the thread that owns the window.
    pub fn new(
        window: isize,
        on_click: impl Fn(TaskbarButton) + Send + Sync + 'static,
    ) -> Result<Self> {
        let window = HWND(window as *mut c_void);
        let _ = ON_CLICK.set(Box::new(on_click));
        unsafe {
            BUTTONS_READY.get_or_init(|| RegisterWindowMessageW(w!("TaskbarButtonCreated")));
            SetWindowSubclass(window, Some(window_proc), 1, 0).ok()?;
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            list.HrInit()?;
            let icons = [
                icon(|x, y| (3..6).contains(&x) || (x >= 6 && in_triangle(19 - x, y)))?,
                icon(|x, y| x >= 5 && in_triangle(x - 2, y))?,
                icon(|x, y| {
                    (4..20).contains(&y) && ((5..10).contains(&x) || (14..19).contains(&x))
                })?,
                icon(|x, y| {
                    (18..21).contains(&x) || ((4..18).contains(&x) && in_triangle(x - 1, y))
                })?,
            ];
            Ok(Self { list, window, icons })
        }
    }

    /// Shows the buttons. Windows ignores this until the taskbar button exists.
    pub fn update(&self, playing: bool, first: bool) {
        let button = |id, icon, tip: &str| {
            let mut b = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: id,
                hIcon: icon,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            for (to, from) in b.szTip.iter_mut().zip(tip.encode_utf16()) {
                *to = from;
            }
            b
        };
        let [previous, play, pause, next] = self.icons;
        let buttons = [
            button(0, previous, "Previous"),
            if playing { button(1, pause, "Pause") } else { button(1, play, "Play") },
            button(2, next, "Next"),
        ];
        let result = unsafe {
            if first {
                self.list.ThumbBarAddButtons(self.window, &buttons)
            } else {
                self.list.ThumbBarUpdateButtons(self.window, &buttons)
            }
        };
        if let Err(e) = result {
            log::debug!("Taskbar buttons: {e}");
        }
    }
}

fn in_triangle(x: i32, y: i32) -> bool {
    (y - 12).abs() * 14 <= (18 - x) * 9 && x >= 3
}

/// Draws a white 24-pixel icon.
fn icon(inside: impl Fn(i32, i32) -> bool) -> Result<HICON> {
    let (mut mask, mut color) = (Vec::new(), Vec::new());
    for y in 0..24 {
        for x in 0..24 {
            let on = inside(x, y);
            color.extend([if on { 255u8 } else { 0 }; 4]);
        }
        for byte in 0..4 {
            let bits = (0..8).filter(|b| byte * 8 + b >= 24 || !inside(byte * 8 + b, y));
            mask.push(bits.fold(0u8, |m, b| m | (0x80 >> b)));
        }
    }
    Ok(unsafe { CreateIcon(None, 24, 24, 1, 32, mask.as_ptr(), color.as_ptr()) }?)
}

pub static TASKBAR_CREATED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_COMMAND && (w.0 >> 16) as u32 == THBN_CLICKED {
        let button = match w.0 & 0xffff {
            0 => TaskbarButton::Previous,
            1 => TaskbarButton::PlayPause,
            _ => TaskbarButton::Next,
        };
        if let Some(f) = ON_CLICK.get() {
            f(button);
        }
        return LRESULT(0);
    }
    if Some(&message) == BUTTONS_READY.get() {
        // Also sent again when Explorer restarts.
        TASKBAR_CREATED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_copy_hands_over_its_files() {
        let dir = crate::test_dir("pipe");
        assert!(!send_to_running(&dir, &[]));
        let (tx, rx) = std::sync::mpsc::channel();
        listen(&dir, move |files| tx.send(files).unwrap());
        let files = vec![PathBuf::from("C:\\ä b.mp3"), PathBuf::from("C:\\c.mp3")];
        for wanted in [files, Vec::new()] {
            while !send_to_running(&dir, &wanted) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(rx.recv().unwrap(), wanted);
        }
    }
}
