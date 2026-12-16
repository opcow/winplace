//! The notification-area icon and its menu: the one place to place a window,
//! see what is placed, and change or undo it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW,
    HICON, HMENU, ICONINFO, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow,
    SetMenuDefaultItem, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_NULL, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};

use crate::apps::{self, App};
use crate::picker::{self, WM_PICKED};
use crate::util::*;
use crate::win::window_pid;

const CLASS: &str = "winplace-tray";
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_MENU: u32 = WM_APP + 2;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "winplace";

const ID_PLACE: u32 = 1;
const ID_STARTUP: u32 = 2;
const ID_HELP: u32 = 3;
const ID_QUIT: u32 = 4;
const ID_APPS: u32 = 100; // then 4 per app: open, change, undo

/// A window of ours is open (the picker, or a question): one thing at a time.
static BUSY: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static ICON: AtomicUsize = AtomicUsize::new(0);

const HELP: &str = "\
winplace opens an app's window in the same place and size every time.

To place a window: click the winplace icon, choose Place a window, and click the window. \
Move and size it the way you want, then click OK.

How it works: winplace changes the app's shortcuts (in Start, on the taskbar and on the \
desktop) to open the app through winplace.exe, which then moves the window into place. \
The original shortcuts are kept; Undo puts them back.

Each placed app is listed in this menu, with where it opens and which shortcuts were changed.

You can also right-click a shortcut and choose Place window (winplace), under Show more options.";

fn find_running() -> HWND {
    let cls = wide(CLASS);
    unsafe { FindWindowW(cls.as_ptr(), std::ptr::null()) }
}

pub fn is_running() -> bool {
    !find_running().is_null()
}

/// Close the running tray icon, if any.
pub fn quit_running() {
    let h = find_running();
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
    }
}

pub fn startup_enabled() -> bool {
    reg_get(RUN_KEY, RUN_VALUE).is_some()
}

pub fn set_startup(on: bool) -> Result<(), String> {
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        reg_set(RUN_KEY, RUN_VALUE, &format!("\"{}\" --tray", exe.display()))
    } else {
        reg_delete_value(RUN_KEY, RUN_VALUE);
        Ok(())
    }
}

/// Run the tray icon until Quit. If it is already running, open its menu.
pub fn run(welcome: bool) -> i32 {
    unsafe {
        let name = wide("Local\\winplace-tray");
        CreateMutexW(std::ptr::null(), 0, name.as_ptr()); // held until exit
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let h = find_running();
            if !h.is_null() {
                AllowSetForegroundWindow(window_pid(h));
                PostMessageW(h, WM_SHOW_MENU, 0, 0);
            }
            return 0;
        }

        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = wide(CLASS);
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = cls.as_ptr();
        RegisterClassExW(&wc);
        let title = wide("winplace");
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        let tc = wide("TaskbarCreated");
        TASKBAR_CREATED.store(RegisterWindowMessageW(tc.as_ptr()), Ordering::Relaxed);
        ICON.store(make_icon() as usize, Ordering::Relaxed);
        add_icon(hwnd, welcome);
        // Read the shortcuts now, so the menu opens quickly the first time.
        std::thread::spawn(|| {
            crate::shell::com_init();
            apps::placed_apps();
        });

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    0
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

fn copy_into(dst: &mut [u16], s: &str) {
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().chain(std::iter::once(0))) {
        *d = c;
    }
    if let Some(last) = dst.last_mut() {
        *last = 0;
    }
}

fn add_icon(hwnd: HWND, welcome: bool) {
    let mut nid = icon_data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = ICON.load(Ordering::Relaxed) as HICON;
    copy_into(&mut nid.szTip, "winplace: click to place a window");
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &nid);
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &nid);
    }
    if welcome {
        let mut nid = icon_data(hwnd);
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;
        copy_into(&mut nid.szInfoTitle, "winplace is ready");
        copy_into(
            &mut nid.szInfo,
            "Click the winplace icon to place a window, so its app always opens it in the same spot.",
        );
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAY => {
                let event = (lparam & 0xFFFF) as u32;
                if event == NIN_SELECT || event == (NIN_SELECT | NINF_KEY) || event == WM_CONTEXTMENU {
                    show_menu(hwnd);
                }
                0
            }
            WM_SHOW_MENU => {
                show_menu(hwnd);
                0
            }
            WM_PICKED => {
                let target = wparam as isize;
                if target == 0 {
                    BUSY.store(false, Ordering::SeqCst);
                } else {
                    spawn_job(move || apps::place(target as HWND, Vec::new(), Vec::new()));
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                let nid = icon_data(hwnd);
                Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
                0
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                // Explorer restarted: show the icon again.
                add_icon(hwnd, false);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Run `f` on its own thread (it shows message boxes), one at a time.
fn start_job(f: impl FnOnce() -> Outcome + Send + 'static) {
    if !BUSY.swap(true, Ordering::SeqCst) {
        spawn_job(f);
    }
}

/// Like start_job, for a caller that already set BUSY.
fn spawn_job(f: impl FnOnce() -> Outcome + Send + 'static) {
    std::thread::spawn(move || {
        crate::shell::com_init();
        show(f());
        BUSY.store(false, Ordering::SeqCst);
    });
}

fn append(menu: HMENU, flags: u32, id: usize, text: &str) {
    let t = wide(text.replace('&', "&&"));
    unsafe { AppendMenuW(menu, flags, id, t.as_ptr()) };
}

fn separator(menu: HMENU) {
    unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null()) };
}

fn show_menu(hwnd: HWND) {
    if BUSY.load(Ordering::SeqCst) {
        return; // a winplace window is already open
    }
    let apps = apps::placed_apps();
    unsafe {
        let menu = CreatePopupMenu();
        append(menu, MF_STRING, ID_PLACE as usize, "Place a window…");
        SetMenuDefaultItem(menu, ID_PLACE, 0);
        separator(menu);
        if apps.is_empty() {
            append(menu, MF_STRING | MF_GRAYED, 0, "No windows placed yet");
        } else {
            append(menu, MF_STRING | MF_GRAYED, 0, "Placed apps:");
            for (i, app) in apps.iter().enumerate() {
                let base = (ID_APPS + 4 * i as u32) as usize;
                let sub = CreatePopupMenu();
                append(sub, MF_STRING | MF_GRAYED, 0, &format!("Opens {}", app.placement()));
                separator(sub);
                append(sub, MF_STRING, base, "Open");
                append(sub, MF_STRING, base + 1, "Change position…");
                append(sub, MF_STRING, base + 2, "Undo");
                separator(sub);
                append(sub, MF_STRING | MF_GRAYED, 0, "Changed:");
                for l in app.labels() {
                    append(sub, MF_STRING | MF_GRAYED, 0, &format!("    {l}"));
                }
                append(menu, MF_POPUP, sub as usize, &format!("    {}", app.name));
            }
        }
        separator(menu);
        let startup = if startup_enabled() { MF_CHECKED } else { 0 };
        append(menu, MF_STRING | startup, ID_STARTUP as usize, "Start with Windows");
        append(menu, MF_STRING, ID_HELP as usize, "How winplace works");
        append(menu, MF_STRING, ID_QUIT as usize, "Quit");

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, std::ptr::null())
            as u32;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        run_command(hwnd, cmd, apps);
    }
}

fn run_command(hwnd: HWND, cmd: u32, apps: Vec<App>) {
    match cmd {
        0 => {}
        ID_PLACE => {
            if !BUSY.swap(true, Ordering::SeqCst) {
                picker::start(hwnd);
            }
        }
        ID_STARTUP => {
            if let Err(e) = set_startup(!startup_enabled()) {
                start_job(move || Err(e));
            }
        }
        ID_HELP => start_job(|| Ok(Some(HELP.into()))),
        ID_QUIT => unsafe {
            DestroyWindow(hwnd);
        },
        c if c >= ID_APPS => {
            let (i, action) = (((c - ID_APPS) / 4) as usize, (c - ID_APPS) % 4);
            let Some(app) = apps.into_iter().nth(i) else { return };
            match action {
                0 => start_job(move || app.open()),
                1 => start_job(move || apps::change(app)),
                2 => start_job(move || apps::undo(app)),
                _ => {}
            }
        }
        _ => {}
    }
}

/// The tray icon, drawn here: a window with a blue title bar and a smaller
/// window placed inside it.
fn make_icon() -> HICON {
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.max(16);
    let s = size as f32 / 16.0;
    // Rounded rectangle test, in 16-unit coordinates.
    let inside = |x: f32, y: f32, l: f32, t: f32, r: f32, b: f32, rad: f32| {
        let cx = x.clamp(l + rad, r - rad);
        let cy = y.clamp(t + rad, b - rad);
        x >= l && x <= r && y >= t && y <= b && (x - cx).powi(2) + (y - cy).powi(2) <= rad * rad
    };
    let color = |x: f32, y: f32| -> Option<[u8; 3]> {
        if inside(x, y, 4.0, 8.0, 10.0, 12.5, 0.8) {
            Some([0, 120, 212])
        } else if inside(x, y, 1.5, 2.5, 14.5, 13.5, 1.2) {
            Some(if y < 5.2 { [0, 120, 212] } else { [255, 255, 255] })
        } else if inside(x, y, 0.5, 1.5, 15.5, 14.5, 2.0) {
            Some([40, 40, 40])
        } else {
            None
        }
    };
    const N: usize = 4; // samples per side, per pixel
    let mut px = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for pxi in 0..size {
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..N {
                for sx in 0..N {
                    let x = (pxi as f32 + (sx as f32 + 0.5) / N as f32) / s;
                    let y = (py as f32 + (sy as f32 + 0.5) / N as f32) / s;
                    if let Some([cr, cg, cb]) = color(x, y) {
                        r += cr as u32;
                        g += cg as u32;
                        b += cb as u32;
                        n += 1;
                    }
                }
            }
            let i = ((py * size + pxi) * 4) as usize;
            if n > 0 {
                // BGRA; icons take straight (not premultiplied) alpha.
                px[i] = (b / n) as u8;
                px[i + 1] = (g / n) as u8;
                px[i + 2] = (r / n) as u8;
                px[i + 3] = (n * 255 / (N * N) as u32) as u8;
            }
        }
    }
    unsafe {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = size;
        bi.bmiHeader.biHeight = -size;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color_bm = CreateDIBSection(std::ptr::null_mut(), &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
        let mask = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
        let mask_bm = CreateBitmap(size, size, 1, 1, mask.as_ptr() as *const _);
        let ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask_bm, hbmColor: color_bm };
        let icon = CreateIconIndirect(&ii);
        DeleteObject(color_bm);
        DeleteObject(mask_bm);
        icon
    }
}
