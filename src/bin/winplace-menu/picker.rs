//! "Place a window…": a crosshair over the whole screen. The window under it
//! is outlined and named, a click picks it, and Esc or a right-click cancels.
//!
//! Two windows: a nearly invisible one over every monitor that takes the
//! mouse, and above it a click-through one that draws the outline and label
//! (magenta is its transparent color).

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DT_CALCRECT, DT_END_ELLIPSIS,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC,
    HDC, HFONT, InvalidateRect, PAINTSTRUCT, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassNameW, GetClientRect, GetCursorPos,
    GetSystemMetrics, HWND_TOPMOST, IDC_CROSS, IsIconic, KillTimer, LWA_ALPHA, LWA_COLORKEY,
    LoadCursorW, PostMessageW, RegisterClassExW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor,
    SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::util::wide;
use crate::win::*;

/// Posted to the owner when done: wParam is the window picked, or 0 if cancelled.
pub const WM_PICKED: u32 = WM_APP + 3;

const OVERLAY_CLASS: &str = "winplace-pick";
const FRAME_CLASS: &str = "winplace-pick-frame";
const KEY: u32 = rgb(255, 0, 255);
const ACCENT: u32 = rgb(0, 120, 212);
const LABEL_BG: u32 = rgb(32, 32, 32);
const TIMEOUT_MS: u32 = 60_000;

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

struct Picker {
    owner: HWND,
    overlay: HWND,
    frame: HWND,
    font: HFONT,
    scale: f32,
    target: HWND,
    pressed: bool,
    text: Vec<u16>,
    /// Outline the frame window's edges (false: just a label by the cursor).
    outline: bool,
    border: i32,
    /// The label, in the frame window's coordinates.
    label: RECT,
}

thread_local! {
    static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
}

pub fn start(owner: HWND) {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        for (name, proc) in [
            (OVERLAY_CLASS, overlay_proc as unsafe extern "system" fn(_, _, _, _) -> _),
            (FRAME_CLASS, frame_proc),
        ] {
            let cls = wide(name);
            let mut wc: WNDCLASSEXW = std::mem::zeroed();
            wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            wc.lpfnWndProc = Some(proc);
            wc.hInstance = hinst;
            wc.lpszClassName = cls.as_ptr();
            RegisterClassExW(&wc); // fails harmlessly when already registered
        }

        let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        let ocls = wide(OVERLAY_CLASS);
        let overlay = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            ocls.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        // Alpha 1 of 255: invisible, but it still gets the mouse.
        SetLayeredWindowAttributes(overlay, 0, 1, LWA_ALPHA);

        let fcls = wide(FRAME_CLASS);
        let frame = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            fcls.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        SetLayeredWindowAttributes(frame, KEY, 255, LWA_COLORKEY);

        let scale = GetDpiForWindow(overlay).max(96) as f32 / 96.0;
        let face = wide("Segoe UI");
        let font = CreateFontW(
            -(15.0 * scale) as i32,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        );

        PICKER.with_borrow_mut(|p| {
            *p = Some(Picker {
                owner,
                overlay,
                frame,
                font,
                scale,
                target: std::ptr::null_mut(),
                pressed: false,
                text: Vec::new(),
                outline: false,
                border: (3.0 * scale).round().max(2.0) as i32,
                label: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            })
        });
        ShowWindow(overlay, SW_SHOW);
        SetForegroundWindow(overlay);
        SetFocus(overlay);
        SetTimer(overlay, 1, TIMEOUT_MS, None);
    }
    update();
}

/// The top window under the point that winplace could place.
fn window_at(pt: POINT) -> HWND {
    let me = unsafe { GetCurrentProcessId() };
    top_level_windows()
        .into_iter()
        .find(|&h| {
            window_pid(h) != me
                && is_candidate(h)
                && unsafe { IsIconic(h) } == 0
                && !cloaked(h)
                && !is_shell(h)
                && frame_rect(h).is_some_and(|r| {
                    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
                })
        })
        .unwrap_or(std::ptr::null_mut())
}

/// Windows on other virtual desktops, and hidden app windows, are "cloaked".
fn cloaked(h: HWND) -> bool {
    let mut v = 0u32;
    let hr = unsafe {
        DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut v as *mut u32 as *mut _, 4)
    };
    hr == 0 && v != 0
}

/// The desktop and the taskbar.
fn is_shell(h: HWND) -> bool {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

/// Follow the mouse: outline the window under it.
fn update() {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    let target = window_at(pt);
    let move_to = PICKER.with_borrow_mut(|p| {
        let p = p.as_mut()?;
        if !target.is_null() && target == p.target {
            return None; // same window: nothing to redraw
        }
        p.target = target;
        let outline = if target.is_null() { None } else { frame_rect(target) };
        let text = match outline {
            Some(_) => {
                let mut t: String = window_title(target).chars().take(60).collect();
                t.push_str("   ·   click to place it, Esc to cancel");
                t
            }
            None => "Click the window to place   ·   Esc to cancel".into(),
        };
        p.text = text.encode_utf16().collect();

        // Measure the text.
        let mut tr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            let hdc: HDC = GetDC(p.frame);
            let old = SelectObject(hdc, p.font);
            DrawTextW(hdc, p.text.as_ptr(), p.text.len() as i32, &mut tr, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(hdc, old);
            ReleaseDC(p.frame, hdc);
        }
        let pad = (10.0 * p.scale) as i32;
        let (lw, lh) = (tr.right + 2 * pad, tr.bottom + pad);

        let t = p.border;
        let win = match outline {
            Some(r) => {
                p.outline = true;
                let win = RECT { left: r.left - t, top: r.top - t, right: r.right + t, bottom: r.bottom + t };
                let w = win.right - win.left;
                p.label = RECT { left: t, top: t, right: (t + lw).min(w - t), bottom: t + lh };
                win
            }
            None => {
                p.outline = false;
                let (x, y) = (pt.x + (18.0 * p.scale) as i32, pt.y + (22.0 * p.scale) as i32);
                p.label = RECT { left: 0, top: 0, right: lw, bottom: lh };
                RECT { left: x, top: y, right: x + lw, bottom: y + lh }
            }
        };
        Some((p.frame, win))
    });
    if let Some((frame, r)) = move_to {
        unsafe {
            SetWindowPos(
                frame,
                HWND_TOPMOST,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(frame, std::ptr::null(), 1);
        }
    }
}

fn finish(pick: bool) {
    let Some(p) = PICKER.with_borrow_mut(|p| p.take()) else { return };
    let target = if pick { p.target } else { std::ptr::null_mut() };
    unsafe {
        KillTimer(p.overlay, 1);
        ReleaseCapture();
        DestroyWindow(p.frame);
        DestroyWindow(p.overlay);
        DeleteObject(p.font);
        PostMessageW(p.owner, WM_PICKED, target as usize, 0);
    }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_CROSS));
                1
            }
            WM_MOUSEMOVE => {
                update();
                0
            }
            WM_LBUTTONDOWN => {
                // Pick on release, so the app under it never sees half a click.
                SetCapture(hwnd);
                PICKER.with_borrow_mut(|p| p.as_mut().map(|p| p.pressed = true));
                0
            }
            WM_LBUTTONUP => {
                update();
                let ok = PICKER.with_borrow(|p| p.as_ref().is_some_and(|p| p.pressed && !p.target.is_null()));
                if ok {
                    finish(true);
                }
                0
            }
            WM_RBUTTONDOWN | WM_TIMER => {
                finish(false);
                0
            }
            WM_KEYDOWN if wparam == VK_ESCAPE as usize => {
                finish(false);
                0
            }
            WM_ACTIVATE if (wparam & 0xFFFF) as u32 == WA_INACTIVE => {
                finish(false);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetClientRect(hwnd, &mut rc);
        fill(hdc, rc, KEY);
        PICKER.with_borrow(|p| {
            let Some(p) = p else { return };
            if p.outline {
                let t = p.border;
                fill(hdc, RECT { bottom: t, ..rc }, ACCENT);
                fill(hdc, RECT { top: rc.bottom - t, ..rc }, ACCENT);
                fill(hdc, RECT { right: t, ..rc }, ACCENT);
                fill(hdc, RECT { left: rc.right - t, ..rc }, ACCENT);
            }
            fill(hdc, p.label, LABEL_BG);
            let old = SelectObject(hdc, p.font);
            SetTextColor(hdc, rgb(255, 255, 255));
            SetBkMode(hdc, TRANSPARENT as i32);
            let pad = (10.0 * p.scale) as i32;
            let mut r = RECT { left: p.label.left + pad, right: p.label.right - pad, ..p.label };
            DrawTextW(
                hdc,
                p.text.as_ptr(),
                p.text.len() as i32,
                &mut r,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(hdc, old);
        });
        EndPaint(hwnd, &ps);
        0
    }
}

fn fill(hdc: HDC, r: RECT, color: u32) {
    unsafe {
        let b = CreateSolidBrush(color);
        FillRect(hdc, &r, b);
        DeleteObject(b);
    }
}
