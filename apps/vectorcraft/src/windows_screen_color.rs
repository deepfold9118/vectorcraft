//! Windows: Sample Color from Screen (`vectorcraft_ui_egui::screen_color`). Windows has no system
//! color sampler, so VectorCraft shows its own, on a thread of its own:
//!
//! - It takes a picture of the whole desktop (every monitor) with GDI as it starts, and samples
//!   that picture, so the colors are the pixels as they were shown, before any magnifier covered
//!   them.
//! - Started by a click (the Color Picker's button, `ui.sampleScreenColor`), it covers the desktop
//!   with that picture in a window of its own: a click picks the pixel under the pointer, and
//!   Escape, a right-click or switching to another app cancels.
//! - Started while a press made on the canvas is held (an Eyedropper press dragged off the canvas,
//!   [`Request::held`]), the release picks the pixel under the pointer, wherever it is, and Escape
//!   cancels. The pointer and the button are read from the system (`GetCursorPos`,
//!   `GetAsyncKeyState`): the press belongs to VectorCraft's window, which keeps the mouse.
//! - With [`Request::magnifier`], a magnifier follows the pointer: [`ACROSS`] × [`ACROSS`] pixels
//!   around it enlarged, the pixel under it outlined in black and white, and below them a chip of
//!   its color and its hex.
//!
//! The pixels are the display's sRGB values, as the other systems' samplers answer.
//!
//! GDI and window messages have no safe binding; this module allows `unsafe_code`.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use vectorcraft_ui_egui::screen_color::{Answer, Request, StartSampler};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint, BitBlt, CAPTUREBLT, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLORONCOLOR,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, FF_SWISS,
    FW_NORMAL, FillRect, FrameRect, GetDC, GetDeviceCaps, GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, InvalidateRect, LOGPIXELSX,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS, PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectObject, SetBkMode,
    SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT, TextOutW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, IDC_CROSS, LoadCursorW, MSG,
    PM_REMOVE, PeekMessageW, PostQuitMessage, RegisterClassW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_SHOWNOACTIVATE, SetCursor, SetForegroundWindow, ShowWindow, TranslateMessage, ULW_OPAQUE, UpdateLayeredWindow,
    WM_ACTIVATEAPP, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// The pixels across (and down) the magnifier shows around the pointer: an odd number, so that the
/// pixel under the pointer is the middle one.
const ACROSS: i32 = 15;
/// How long a held sampler waits before it takes the picture: VectorCraft draws the canvas without
/// its own magnifier first.
const SETTLE: Duration = Duration::from_millis(80);
/// How long a sampler waits for a pick at most.
const MOST: Duration = Duration::from_secs(600);

/// VectorCraft's screen color sampler; `ui` is woken when it answers.
pub fn sampler(ui: egui::Context) -> StartSampler {
    Box::new(move |request: Request| {
        let (tx, rx) = channel();
        let ui = ui.clone();
        std::thread::Builder::new()
            .name("screen color sampler".into())
            .spawn(move || {
                let answer = sample(request);
                // The UI may be gone (the app quitting): nothing waits for the color then.
                let _ = tx.send(answer);
                ui.request_repaint();
            })
            .map_err(|e| format!("can't start the screen color sampler: {e}"))?;
        Ok(rx)
    })
}

/// Runs one sampler as `request` asks: the picked color, `None` when canceled, or an error.
fn sample(request: Request) -> Answer {
    if request.held {
        std::thread::sleep(SETTLE);
    }
    let shot = Shot::take()?;
    if request.held { held(&shot, request.magnifier) } else { clicked(&shot, request.magnifier) }
}

/// A picture of the whole desktop, in a memory DC: 32-bit BGRX rows from the top.
struct Shot {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *const u8,
    /// The desktop's top-left corner in screen coordinates (left of or above the primary monitor
    /// when a monitor is there), and its size.
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// Screen pixels per point (the system's DPI over 96).
    scale: f32,
}

impl Shot {
    fn take() -> Result<Self, String> {
        // SAFETY: plain GDI calls on handles made here; each is checked, and `Drop` releases them.
        unsafe {
            let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
            let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
            if w <= 0 || h <= 0 {
                return Err("the desktop has no size".into());
            }
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err("can't read the screen".into());
            }
            let scale = (GetDeviceCaps(Some(screen), LOGPIXELSX) as f32 / 96.0).clamp(1.0, 4.0);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            let Ok(bitmap) = bitmap.map_err(|e| e.to_string()) else {
                let _ = DeleteDC(dc);
                ReleaseDC(None, screen);
                return Err("can't make a picture of the screen".into());
            };
            let old = SelectObject(dc, bitmap.into());
            let shot = Self { dc, bitmap, old, bits: bits as *const u8, x, y, w, h, scale };
            let copied = BitBlt(dc, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
            ReleaseDC(None, screen);
            copied.map_err(|e| format!("can't copy the screen: {e}"))?;
            Ok(shot)
        }
    }

    /// The color of the pixel at screen point `p` (the nearest one on the desktop), as sRGB
    /// components.
    fn pixel(&self, p: POINT) -> [f32; 3] {
        let [r, g, b] = self.rgb(p);
        [r, g, b].map(|v| f32::from(v) / 255.0)
    }

    fn rgb(&self, p: POINT) -> [u8; 3] {
        let col = (p.x - self.x).clamp(0, self.w - 1) as usize;
        let row = (p.y - self.y).clamp(0, self.h - 1) as usize;
        let i = (row * self.w as usize + col) * 4;
        // SAFETY: `bits` holds `w` × `h` 4-byte pixels while the bitmap lives, and `col` and `row`
        // are inside them.
        let px = unsafe { std::slice::from_raw_parts(self.bits.add(i), 3) };
        [px[2], px[1], px[0]]
    }
}

impl Drop for Shot {
    fn drop(&mut self) {
        // SAFETY: the handles were made in `take` and are released once.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The magnifier's layout for a scale: the side of an enlarged pixel, the margin, the strip with
/// the color, and the whole card's size.
#[derive(Clone, Copy)]
struct Layout {
    cell: i32,
    pad: i32,
    strip: i32,
    w: i32,
    h: i32,
}

impl Layout {
    fn new(scale: f32) -> Self {
        let cell = (9.0 * scale).round().max(4.0) as i32;
        let pad = (4.0 * scale).round().max(2.0) as i32;
        let strip = (22.0 * scale).round().max(12.0) as i32;
        let side = cell * ACROSS;
        Self { cell, pad, strip, w: side + 2 * pad, h: side + strip + 2 * pad }
    }

    /// Where the card goes for the pointer at `p`: below and right of it, or on the other side
    /// where that leaves the monitor it is on.
    fn place(&self, p: POINT, scale: f32) -> RECT {
        let off = (26.0 * scale).round() as i32;
        // SAFETY: plain monitor queries.
        let mon = unsafe {
            let m = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(m, &mut info).as_bool() {
                info.rcMonitor
            } else {
                RECT { left: p.x - 2000, top: p.y - 2000, right: p.x + 2000, bottom: p.y + 2000 }
            }
        };
        let mut x = p.x + off;
        if x + self.w > mon.right {
            x = p.x - off - self.w;
        }
        let mut y = p.y + off;
        if y + self.h > mon.bottom {
            y = p.y - off - self.h;
        }
        RECT { left: x, top: y, right: x + self.w, bottom: y + self.h }
    }
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16)
}

/// Fills `r` of `dc` with `c`.
///
/// SAFETY: `dc` is a valid device context.
unsafe fn fill(dc: HDC, r: RECT, c: COLORREF) {
    // SAFETY: the brush is made and deleted here; `dc` is valid (the caller's promise).
    unsafe {
        let brush = CreateSolidBrush(c);
        FillRect(dc, &r, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// Outlines `r` of `dc` one pixel wide in `c`.
///
/// SAFETY: `dc` is a valid device context.
unsafe fn frame(dc: HDC, r: RECT, c: COLORREF) {
    // SAFETY: as [`fill`].
    unsafe {
        let brush = CreateSolidBrush(c);
        FrameRect(dc, &r, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// Draws the magnifier for the pointer at `p` into `dc` with its top-left corner at `(x, y)`.
///
/// SAFETY: `dc` is a valid device context.
unsafe fn draw(dc: HDC, x: i32, y: i32, shot: &Shot, p: POINT, l: Layout) {
    let side = l.cell * ACROSS;
    let card = RECT { left: x, top: y, right: x + l.w, bottom: y + l.h };
    let (zx, zy) = (x + l.pad, y + l.pad);
    let half = ACROSS / 2;
    let c = shot.rgb(p);
    // SAFETY: GDI calls on `dc` (valid: the caller's promise) and on the picture's DC.
    unsafe {
        fill(dc, card, rgb(43, 43, 43));
        frame(dc, card, rgb(90, 90, 90));
        SetStretchBltMode(dc, COLORONCOLOR);
        let _ = StretchBlt(dc, zx, zy, side, side, Some(shot.dc), p.x - shot.x - half, p.y - shot.y - half, ACROSS, ACROSS, SRCCOPY);
        // The pixel under the pointer, in black and white so it shows on any color.
        let (cx, cy) = (zx + half * l.cell, zy + half * l.cell);
        frame(dc, RECT { left: cx - 1, top: cy - 1, right: cx + l.cell + 1, bottom: cy + l.cell + 1 }, rgb(0, 0, 0));
        frame(dc, RECT { left: cx, top: cy, right: cx + l.cell, bottom: cy + l.cell }, rgb(255, 255, 255));
        // Its color: a chip and the hex.
        let mid = zy + side + l.strip / 2;
        let chip = (l.strip * 6 / 11).max(8);
        let chip_r = RECT { left: zx + 2, top: mid - chip / 2, right: zx + 2 + chip, bottom: mid - chip / 2 + chip };
        fill(dc, chip_r, rgb(c[0], c[1], c[2]));
        frame(dc, chip_r, rgb(150, 150, 150));
        let font_px = (l.strip * 6 / 11).max(9);
        let font = CreateFontW(
            -font_px,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FF_SWISS.0 as u32,
            w!("Segoe UI"),
        );
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(235, 235, 235));
        let text: Vec<u16> = format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]).encode_utf16().collect();
        let _ = TextOutW(dc, chip_r.right + l.pad * 2, mid - font_px * 2 / 3, &text);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
}

/// Whether virtual key `vk` is down now.
fn down(vk: u16) -> bool {
    // SAFETY: a plain key-state query.
    (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0
}

/// The window class both samplers' windows use; registered on first use (a second registration
/// fails harmlessly).
fn class(name: PCWSTR) {
    let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), lpszClassName: name, ..Default::default() };
    // SAFETY: the class names a window procedure of the right signature and a static name.
    unsafe {
        RegisterClassW(&wc);
    }
}

/// The sampler started while a press is held: picks where it is released.
fn held(shot: &Shot, magnifier: bool) -> Answer {
    // `GetAsyncKeyState` reads the physical buttons: with the buttons swapped, the primary one is
    // the right.
    // SAFETY: a plain system metric.
    let primary = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
    let card = if magnifier { Card::new(shot).ok() } else { None };
    let start = Instant::now();
    loop {
        pump();
        if down(VK_ESCAPE.0) || start.elapsed() > MOST {
            return Ok(None);
        }
        let mut p = POINT::default();
        // SAFETY: writes the cursor position into `p`.
        if unsafe { GetCursorPos(&mut p) }.is_err() {
            return Err("can't read where the pointer is".into());
        }
        if !down(primary.0) {
            return Ok(Some(shot.pixel(p)));
        }
        if let Some(card) = &card {
            card.show_at(shot, p);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// Handles the window messages waiting for this thread.
fn pump() {
    let mut msg = MSG::default();
    // SAFETY: the standard message loop for this thread's windows.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// A held sampler's magnifier: a layered window that shows the pointer's pixels and lets every
/// click through.
struct Card {
    hwnd: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    layout: Layout,
}

impl Card {
    fn new(shot: &Shot) -> Result<Self, String> {
        let layout = Layout::new(shot.scale);
        let name = w!("VectorCraftScreenColorCard");
        class(name);
        // SAFETY: a window of the class just registered, and GDI objects released in `Drop`.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                name,
                w!(""),
                WS_POPUP,
                0,
                0,
                layout.w,
                layout.h,
                None,
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: layout.w,
                    biHeight: -layout.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let made = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            ReleaseDC(None, screen);
            let bitmap = match made {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    let _ = DestroyWindow(hwnd);
                    return Err(e.to_string());
                }
            };
            let old = SelectObject(dc, bitmap.into());
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Ok(Self { hwnd, dc, bitmap, old, layout })
        }
    }

    fn show_at(&self, shot: &Shot, p: POINT) {
        let r = self.layout.place(p, shot.scale);
        // SAFETY: draws into this card's own DC, then hands it to its window.
        unsafe {
            draw(self.dc, 0, 0, shot, p, self.layout);
            let at = POINT { x: r.left, y: r.top };
            let size = windows::Win32::Foundation::SIZE { cx: self.layout.w, cy: self.layout.h };
            let src = POINT::default();
            let blend = BLENDFUNCTION { SourceConstantAlpha: 255, ..Default::default() };
            let _ = UpdateLayeredWindow(self.hwnd, None, Some(&at), Some(&size), Some(self.dc), Some(&src), COLORREF(0), Some(&blend), ULW_OPAQUE);
        }
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: the handles were made in `new` and are released once.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// What the click sampler's window procedure works with, on the sampler's thread.
struct Clicking {
    shot: *const Shot,
    magnifier: bool,
    layout: Layout,
    /// The magnifier's card as last drawn, in screen coordinates.
    card: Option<RECT>,
    answer: Option<Answer>,
}

thread_local! {
    static CLICKING: RefCell<Option<Clicking>> = const { RefCell::new(None) };
}

/// The sampler started by a click: the desktop's picture covers the screen until a click picks.
fn clicked(shot: &Shot, magnifier: bool) -> Answer {
    let name = w!("VectorCraftScreenColorPicker");
    class(name);
    CLICKING.with(|c| *c.borrow_mut() = Some(Clicking { shot, magnifier, layout: Layout::new(shot.scale), card: None, answer: None }));
    // SAFETY: a window of the class just registered, covering the desktop; its procedure reads
    // `CLICKING`, set above, and the picture outlives the window (it is destroyed before this
    // returns).
    let made = unsafe {
        CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, name, w!("Sample Color"), WS_POPUP, shot.x, shot.y, shot.w, shot.h, None, None, None, None)
    };
    let hwnd = match made {
        Ok(h) => h,
        Err(e) => {
            CLICKING.with(|c| c.borrow_mut().take());
            return Err(format!("can't show the screen color sampler: {e}"));
        }
    };
    // SAFETY: plain window calls on the window made above, then this thread's message loop until
    // the window is destroyed (`WM_DESTROY` posts the quit message).
    unsafe {
        let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let start = Instant::now();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if start.elapsed() > MOST {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
    CLICKING.with(|c| c.borrow_mut().take()).and_then(|c| c.answer).unwrap_or(Ok(None))
}

/// Ends the click sampler with `answer`.
///
/// SAFETY: `hwnd` is the click sampler's window.
unsafe fn finish(hwnd: HWND, answer: Answer) {
    CLICKING.with(|c| {
        if let Some(c) = c.borrow_mut().as_mut()
            && c.answer.is_none()
        {
            c.answer = Some(answer);
        }
    });
    // SAFETY: the caller's window, destroyed once (a destroyed handle fails harmlessly).
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// The client point of an `lParam` holding one (signed 16-bit x and y).
fn point_of(lparam: LPARAM) -> POINT {
    POINT { x: i32::from((lparam.0 & 0xffff) as u16 as i16), y: i32::from(((lparam.0 >> 16) & 0xffff) as u16 as i16) }
}

/// The window procedure of both samplers' windows; only the click sampler's handles messages.
extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let clicking = CLICKING.with(|c| c.borrow().as_ref().map(|c| (c.shot, c.magnifier, c.layout, c.card)));
    // The held sampler's card: nothing to handle.
    let Some((shot, magnifier, layout, card)) = clicking else {
        // SAFETY: the default handling of the window's messages.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    // SAFETY: the picture outlives the window ([`clicked`]).
    let shot = unsafe { &*shot };
    // The window covers the desktop: a client point plus the desktop's corner is a screen point.
    let to_screen = |p: POINT| POINT { x: p.x + shot.x, y: p.y + shot.y };
    let to_client = |r: RECT| RECT { left: r.left - shot.x, top: r.top - shot.y, right: r.right - shot.x, bottom: r.bottom - shot.y };
    // SAFETY: handling this window's messages with its own handle.
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_SETCURSOR => {
                if let Ok(cursor) = LoadCursorW(None, IDC_CROSS) {
                    SetCursor(Some(cursor));
                }
                LRESULT(1)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let r = ps.rcPaint;
                let _ = BitBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(shot.dc), r.left, r.top, SRCCOPY);
                if magnifier && let Some(c) = card {
                    let mut p = POINT::default();
                    if GetCursorPos(&mut p).is_ok() {
                        let c = to_client(c);
                        draw(dc, c.left, c.top, shot, p, layout);
                    }
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if magnifier {
                    let p = to_screen(point_of(lparam));
                    let new = layout.place(p, shot.scale);
                    if let Some(old) = card {
                        let _ = InvalidateRect(Some(hwnd), Some(&to_client(old)), false);
                    }
                    let _ = InvalidateRect(Some(hwnd), Some(&to_client(new)), false);
                    CLICKING.with(|c| {
                        if let Some(c) = c.borrow_mut().as_mut() {
                            c.card = Some(new);
                        }
                    });
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                finish(hwnd, Ok(Some(shot.pixel(to_screen(point_of(lparam))))));
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                finish(hwnd, Ok(None));
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => {
                finish(hwnd, Ok(None));
                LRESULT(0)
            }
            // Another app came to the front: the sampler cancels rather than cover it.
            WM_ACTIVATEAPP if wparam.0 == 0 => {
                finish(hwnd, Ok(None));
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card holds the enlarged pixels and the strip below them, and sits below and right of
    /// the pointer.
    #[test]
    fn the_card_is_laid_out_for_the_scale() {
        let l = Layout::new(1.0);
        assert_eq!((l.cell, l.pad, l.strip), (9, 4, 22));
        assert_eq!((l.w, l.h), (9 * ACROSS + 8, 9 * ACROSS + 22 + 8));
        let l2 = Layout::new(2.0);
        assert_eq!(l2.cell, 18);
        assert_eq!(point_of(LPARAM(((-5i16 as u16 as isize) << 16) | 7)).y, -5);
    }

    /// The magnifier draws the pixel under the pointer enlarged in its middle and as its chip,
    /// from a real picture of the desktop.
    #[test]
    fn the_magnifier_shows_the_pixel_under_the_pointer() {
        // A session without a desktop to read (a service) has nothing to sample.
        let Ok(shot) = Shot::take() else { return };
        let l = Layout::new(1.0);
        let p = POINT { x: shot.x + shot.w / 2, y: shot.y + shot.h / 2 };
        let want = shot.rgb(p);
        unsafe {
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: l.w,
                    biHeight: -l.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(dc, bitmap.into());
            draw(dc, 0, 0, &shot, p, l);
            let px = std::slice::from_raw_parts(bits as *const u8, (l.w * l.h * 4) as usize);
            let at = |x: i32, y: i32| {
                let i = ((y * l.w + x) * 4) as usize;
                [px[i + 2], px[i + 1], px[i]]
            };
            let half = ACROSS / 2;
            let middle = l.pad + half * l.cell + l.cell / 2;
            assert_eq!(at(middle, middle), want, "the enlarged pixel under the pointer");
            let chip = (l.strip * 6 / 11).max(8);
            assert_eq!(at(l.pad + 2 + chip / 2, l.pad + l.cell * ACROSS + l.strip / 2), want, "the chip");
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
        }
        assert_eq!(shot.pixel(p), want.map(|v| f32::from(v) / 255.0));
    }
}
