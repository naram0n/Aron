//! The on-screen controls: one native button per shortcut, stacked in the top left corner.

use super::{NEXT_SONG, PLAY, PREVIOUS_SONG};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use std::time::{Duration, Instant};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

/// Label, shortcut and the key a click sends. The first row closes the panel.
pub const ROWS: [(&str, &str, VIRTUAL_KEY); 16] = [
    ("Close controls", "C   ✕", VK_C),
    ("Back into Bassed", "P", VK_P),
    ("Play or pause the music", "Ctrl + Space", PLAY),
    ("Next song", "Ctrl + →", NEXT_SONG),
    ("Previous song", "Ctrl + ←", PREVIOUS_SONG),
    ("Next effect", "Space or →", VK_SPACE),
    ("Next effect, instantly", "H", VK_H),
    ("Previous effect", "Backspace", VK_BACK),
    ("Loop this effect", "L or `", VK_L),
    ("Play in order", "R", VK_R),
    ("MilkPanel: edit, playlists", "M", VK_M),
    ("Fullscreen", "F or double-click", VK_F),
    ("Always on top", "F7", VK_F7),
    ("Show the effect's name", "F4", VK_F4),
    ("Show frames per second", "F5", VK_F5),
    ("Leave fullscreen, or go back", "Esc", VK_ESCAPE),
];
const WIDTH: f32 = 330.0;
const ROW: f32 = 30.0;
const MARGIN: f32 = 12.0;
const INFO: f32 = 460.0;

/// Colours are 0x00BBGGRR.
pub struct Colours {
    pub back: u32,
    pub field: u32,
    pub text: u32,
    dim: u32,
    button: u32,
    hot: u32,
    pressed: u32,
    on: u32,
}
pub const DARK: Colours = Colours {
    back: 0x120f0e,
    field: 0x201a18,
    text: 0xffffff,
    dim: 0xd0c0b0,
    button: 0x2a2320,
    hot: 0x4a3a30,
    pressed: 0x705030,
    on: 0x5a3c1c,
};
pub const LIGHT: Colours = Colours {
    back: 0xf3f3f3,
    field: 0xffffff,
    text: 0x1a1a1a,
    dim: 0x505050,
    button: 0xe2e2e2,
    hot: 0xd4d4d4,
    pressed: 0xc0c0c0,
    on: 0xf0cfa8,
};

pub struct Panel {
    main: HWND,
    rows: Vec<HWND>,
    reveal: HWND,
    /// The lines of text in the top right corner.
    info: [Line; 2],
    pub open: bool,
    on: [bool; ROWS.len()],
    scale: f32,
    hot: HWND,
}

struct Line {
    hwnd: HWND,
    text: String,
    /// Left, top, width and height.
    place: [i32; 4],
    at: Instant,
}

/// Follows the monitor's DPI, but shrinks so every row fits in a short or narrow window.
fn fit(dpi: u32, (w, h): (u32, u32)) -> f32 {
    let tall = ROW * ROWS.len() as f32 + 2.0 * MARGIN;
    (dpi as f32 / 96.0).min(h as f32 / tall).min(w as f32 / (WIDTH + 2.0 * MARGIN))
}

fn show(button: HWND, visible: bool) {
    unsafe {
        if IsWindowVisible(button).as_bool() != visible {
            let _ = ShowWindow(button, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }
}

impl Panel {
    pub fn new(main: HWND) -> Result<Self> {
        let button = |label: &str, keys: &str, vk: VIRTUAL_KEY| unsafe {
            let text = HSTRING::from(format!("{label}\t{keys}"));
            let style = WS_CHILD | WS_CLIPSIBLINGS | WINDOW_STYLE(BS_OWNERDRAW as u32);
            let id = HMENU(vk.0 as usize as _);
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("BUTTON"), &text, style, 0, 0, 0, 0, Some(main), Some(id), None, None)
        };
        let line = || -> Result<Line> {
            let hwnd = button("", "", VIRTUAL_KEY(0)).inspect(|b| unsafe {
                // Lets clicks through to the picture.
                let _ = EnableWindow(*b, false);
            })?;
            Ok(Line { hwnd, text: String::new(), place: [0; 4], at: Instant::now() })
        };
        Ok(Panel {
            main,
            rows: ROWS.iter().map(|(label, keys, vk)| button(label, keys, *vk)).collect::<Result<_>>()?,
            reveal: button("Show controls", "C", VK_C)?,
            info: [line()?, line()?],
            open: true,
            on: [false; ROWS.len()],
            scale: 0.0,
            hot: HWND::default(),
        })
    }

    /// Call every frame. Shows two lines in the top right corner, next to the open controls.
    pub fn info(&mut self, size: (u32, u32), texts: [&str; 2]) {
        let px = |v: f32| (v * self.scale) as i32;
        let taken = if self.open { px(WIDTH + 2.0 * MARGIN) } else { px(MARGIN) };
        let w = px(INFO).min(size.0 as i32 - taken - px(MARGIN));
        for (i, (line, text)) in self.info.iter_mut().zip(texts).enumerate() {
            let visible = !text.is_empty() && w > px(100.0);
            let place = [size.0 as i32 - w - px(MARGIN), px(MARGIN) + i as i32 * px(ROW), w, px(ROW)];
            if visible && place != line.place {
                line.place = place;
                unsafe {
                    let _ = MoveWindow(line.hwnd, place[0], place[1], place[2], place[3], true);
                }
            }
            // The frame rate changes all the time; twice a second is readable.
            if visible && text != line.text && line.at.elapsed() > Duration::from_millis(500) {
                line.text = text.into();
                line.at = Instant::now();
                unsafe {
                    let _ = SetWindowTextW(line.hwnd, &HSTRING::from(text));
                    let _ = InvalidateRect(Some(line.hwnd), None, false);
                }
            }
            show(line.hwnd, visible && !line.text.is_empty());
        }
    }

    /// Call every frame. `on` lists the switched-on keys; `active` is false once the mouse has rested.
    pub fn update(&mut self, size: (u32, u32), cursor: POINT, active: bool, on: &[VIRTUAL_KEY]) {
        unsafe {
            let scale = fit(GetDpiForWindow(self.main), size);
            let px = |v: f32| (v * scale) as i32;
            if scale != self.scale {
                self.scale = scale;
                for (i, b) in self.rows.iter().enumerate() {
                    let _ = MoveWindow(*b, px(MARGIN), px(MARGIN) + i as i32 * px(ROW), px(WIDTH), px(ROW), true);
                }
                let _ = MoveWindow(self.reveal, px(MARGIN), px(MARGIN), px(WIDTH * 0.5), px(ROW), true);
            }
            for (i, (label, keys, vk)) in ROWS.iter().enumerate() {
                let now = on.contains(vk);
                if now != self.on[i] {
                    self.on[i] = now;
                    // The tick is part of the text, so screen readers announce it too.
                    let tick = if now { "✓ " } else { "" };
                    let _ = SetWindowTextW(self.rows[i], &HSTRING::from(format!("{tick}{label}\t{keys}")));
                    let _ = InvalidateRect(Some(self.rows[i]), None, false);
                }
            }
            let mut p = cursor;
            let _ = ScreenToClient(self.main, &mut p);
            let height = px(MARGIN * 2.0) + ROWS.len() as i32 * px(ROW);
            let inside = (0..px(WIDTH + 2.0 * MARGIN)).contains(&p.x) && (0..height).contains(&p.y);
            self.rows.iter().for_each(|b| show(*b, self.open));
            show(self.reveal, !self.open && inside && active);

            let hot = WindowFromPoint(cursor);
            if hot != self.hot {
                for b in self.rows.iter().chain([&self.reveal]).filter(|b| **b == hot || **b == self.hot) {
                    let _ = InvalidateRect(Some(*b), None, false);
                }
                self.hot = hot;
            }
        }
    }
}

/// Button messages arriving at the main window. A click becomes that button's key press.
pub fn message(main: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    unsafe {
        match msg {
            WM_COMMAND if matches!((wp.0 >> 16) as u32, BN_CLICKED | BN_DBLCLK) => {
                // Keys stop arriving if a hidden button keeps the focus.
                let _ = SetFocus(Some(main));
                let _ = PostMessageW(Some(main), WM_KEYDOWN, WPARAM(wp.0 & 0xffff), LPARAM(0));
            }
            WM_DRAWITEM => draw(&*(lp.0 as *const DRAWITEMSTRUCT), &DARK),
            _ => return false,
        }
        true
    }
}

/// Draws a flat button. Highlighted if its text starts with a tick or its user data is set.
pub unsafe fn draw(d: &DRAWITEMSTRUCT, c: &Colours) {
    unsafe {
        let mut text = [0u16; 128];
        let n = GetWindowTextW(d.hwndItem, &mut text) as usize;
        let text = String::from_utf16_lossy(&text[..n]);
        let (label, keys) = text.split_once('\t').unwrap_or((&text, ""));
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let on = label.starts_with(['✓', '☑']) || GetWindowLongPtrW(d.hwndItem, GWLP_USERDATA) != 0;
        let back = match (d.itemState.0 & ODS_SELECTED.0 != 0, WindowFromPoint(cursor) == d.hwndItem) {
            (true, _) => c.pressed,
            (_, true) => c.hot,
            _ if on => c.on,
            _ => c.button,
        };
        let mut r = d.rcItem;
        let brush = CreateSolidBrush(COLORREF(back));
        FillRect(d.hDC, &r, brush);
        let _ = DeleteObject(brush.into());

        let height = r.bottom - r.top;
        let mut font = LOGFONTW { lfHeight: -height / 2, lfQuality: CLEARTYPE_QUALITY, ..Default::default() };
        "Segoe UI".encode_utf16().zip(&mut font.lfFaceName).for_each(|(c, f)| *f = c);
        let font = CreateFontIndirectW(&font);
        // Controls that were given a font keep it.
        let own = HFONT(SendMessageW(d.hwndItem, WM_GETFONT, None, None).0 as _);
        let old = SelectObject(d.hDC, if own.is_invalid() { font } else { own }.into());
        SetBkMode(d.hDC, TRANSPARENT);
        if d.itemState.0 & ODS_FOCUS.0 != 0 {
            SetTextColor(d.hDC, COLORREF(c.text));
            DrawFocusRect(d.hDC, &r).ok().ok();
        }
        r.left += height / 3;
        r.right -= height / 3;
        for (part, colour, align) in [(label, c.text, DT_LEFT | DT_END_ELLIPSIS), (keys, c.dim, DT_RIGHT)] {
            if part.is_empty() {
                continue; // DrawTextW crashes on an empty slice.
            }
            SetTextColor(d.hDC, COLORREF(colour));
            let mut part: Vec<u16> = part.encode_utf16().collect();
            DrawTextW(d.hDC, &mut part, &mut r, align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        }
        SelectObject(d.hDC, old);
        let _ = DeleteObject(font.into());
    }
}

#[test]
fn panel_follows_dpi_and_fits_small_windows() {
    assert_eq!(fit(96, (1280, 720)), 1.0);
    assert_eq!(fit(192, (3840, 2160)), 2.0);
    let s = fit(192, (1280, 300));
    assert!(s * (ROW * ROWS.len() as f32 + 2.0 * MARGIN) <= 300.1);
    assert!(fit(96, (200, 900)) * (WIDTH + 2.0 * MARGIN) <= 200.1);
}
