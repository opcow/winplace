//! Working out the winplace command that puts a window back where it is now.
//! Shared by winplace-capture and winplace-menu.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed};

use crate::shell::{self, LinkInfo};
use crate::win::*;

/// Values given by the user instead of the detected ones.
#[derive(Default)]
pub struct Overrides {
    pub program: Option<String>,
    pub args: Option<String>,
    pub icon: Option<(String, i32)>,
    pub aumid: Option<String>,
}

/// Everything needed to print the command and write a shortcut.
pub struct Capture {
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub notes: Vec<String>,
    /// Arguments for winplace.exe, already quoted.
    pub winplace_args: String,
    /// Human-readable placement, e.g. "1280 x 800 at 100, 50".
    pub placement: String,
    pub program: String,
    pub aumid: Option<String>,
    pub icon: Option<(String, i32)>,
}

fn file_name_lower(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Store/UWP apps run inside this host process, which cannot be launched.
pub fn is_frame_host(exe: &Path) -> bool {
    file_name_lower(exe) == "applicationframehost.exe"
}

pub fn is_winplace(target: &str) -> bool {
    file_name_lower(Path::new(target)) == "winplace.exe"
}

/// Does this shortcut start the program `exe_name` (lowercase file name),
/// either directly or through a launcher that names it in its arguments?
pub fn link_starts(l: &LinkInfo, exe_name: &str) -> bool {
    let t = file_name_lower(Path::new(&l.target));
    let in_args = || {
        l.args
            .to_lowercase()
            .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\\' | '/' | '='))
            .any(|w| w == exe_name)
    };
    !exe_name.is_empty() && !is_winplace(&l.target) && (t == exe_name || in_args())
}

/// The app's own shortcut among `links`: the most reliable way to launch it
/// (it survives updates that move the exe) and to learn its taskbar ID.
pub fn app_link<'a>(links: &'a [LinkInfo], exe_path: &Path) -> Option<&'a LinkInfo> {
    if is_frame_host(exe_path) {
        return None;
    }
    let name = file_name_lower(exe_path);
    let full = exe_path.display().to_string();
    // Prefer a shortcut that carries a taskbar ID.
    links
        .iter()
        .filter(|l| link_starts(l, &name))
        .max_by_key(|l| (l.aumid.is_some(), l.target.eq_ignore_ascii_case(&full)))
}

/// The winplace command for `hwnd`. `link` is the app's own shortcut, if known:
/// its target, arguments, icon and taskbar ID are preferred.
pub fn capture(hwnd: HWND, ov: &Overrides, link: Option<&LinkInfo>) -> Result<Capture, String> {
    let title = window_title(hwnd);
    let pid = window_pid(hwnd);
    let exe_path = process_exe_path(pid);
    let exe_disp = exe_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    let exe_name = exe_path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lname = exe_name.to_lowercase();
    let lower = exe_disp.to_lowercase();
    let frame_host = exe_path.as_deref().is_some_and(is_frame_host);
    let mut notes = Vec::new();

    if unsafe { IsIconic(hwnd) } != 0 {
        return Err("The window is minimized: restore it and try again.".into());
    }

    // Placement.
    let (placement, human) = if unsafe { IsZoomed(hwnd) } != 0 {
        let wa = work_area(monitor_of(hwnd));
        (
            format!("--x {} --y {} --maximize", wa.left, wa.top),
            format!("maximized on the monitor at {}, {}", wa.left, wa.top),
        )
    } else {
        let r = frame_rect(hwnd).ok_or("Cannot read the window's position.")?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        (
            format!("--x {} --y {} --width {w} --height {h}", r.left, r.top),
            format!("{w} x {h} at {}, {}", r.left, r.top),
        )
    };
    let link = link.filter(|_| !frame_host);

    // Taskbar ID.
    let aumid = ov
        .aumid
        .clone()
        .or_else(|| shell::window_aumid(hwnd as isize))
        .or_else(|| shell::package_aumid(pid))
        .or_else(|| link.and_then(|l| l.aumid.clone()));

    // What to launch.
    let mut extra = String::new();
    let mut prog_args = String::new();
    let program = if let Some(p) = &ov.program {
        if !p.to_lowercase().ends_with(&lname) && !lname.is_empty() {
            extra = format!(" --exe {}", quote(&exe_name));
        }
        p.clone()
    } else if frame_host {
        // Start Store/UWP apps through the shell by their ID and find them by title.
        extra = format!(" --title {}", quote(&title));
        match &aumid {
            Some(id) => {
                prog_args = format!("shell:AppsFolder\\{id}");
                "explorer.exe".into()
            }
            None => {
                notes.push("Store app - replace PROGRAM with the app's launch command".into());
                "PROGRAM".into()
            }
        }
    } else if lower.contains("\\windowsapps\\") {
        // Packaged apps live in a versioned, locked folder; their alias in
        // %LOCALAPPDATA%\Microsoft\WindowsApps launches them by file name.
        exe_name.clone()
    } else if let Some(l) = link.filter(|l| Path::new(&l.target).exists()) {
        if !l.target.eq_ignore_ascii_case(&exe_disp) {
            // A launcher (e.g. Discord's Update.exe): tell winplace which
            // program's window to wait for.
            extra = format!(" --exe {}", quote(&exe_name));
        }
        prog_args = l.args.clone();
        l.target.clone()
    } else {
        exe_disp.clone()
    };

    if let Some(a) = &ov.args {
        if !prog_args.is_empty() {
            prog_args.push(' ');
        }
        prog_args.push_str(a);
    }

    // Icon: the app's own shortcut icon, else the launched program, else the exe.
    let icon = ov.icon.clone().or_else(|| {
        link.and_then(|l| l.icon.clone().or_else(|| Some((l.target.clone(), 0))))
            .filter(|(p, _)| Path::new(p).exists())
            .or_else(|| Path::new(&program).is_absolute().then(|| (program.clone(), 0)))
            .or_else(|| (!exe_disp.is_empty()).then(|| (exe_disp.clone(), 0)))
    });

    let mut winplace_args = format!("{placement}{extra} -- {}", quote(&program));
    if !prog_args.is_empty() {
        winplace_args.push(' ');
        winplace_args.push_str(&prog_args);
    }

    Ok(Capture {
        title,
        exe_path,
        notes,
        winplace_args,
        placement: human,
        program,
        aumid,
        icon,
    })
}

/// winplace.exe from the same folder as this program.
pub fn winplace_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("winplace.exe")))
        .unwrap_or_else(|| PathBuf::from("winplace.exe"))
}

pub fn quote(s: &str) -> String {
    if s.contains([' ', '\t', '&', '(', ')']) || s.is_empty() {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}
