//! winplace-capture: print the winplace command that reproduces a window's
//! current position and size.
//!
//!   winplace-capture                 click the window you want within 5 seconds
//!   winplace-capture --title TEXT    windows whose title contains TEXT
//!   winplace-capture --exe NAME      windows of a program, e.g. --exe notepad
//!   winplace-capture --list          every normal window on screen

#[path = "../win.rs"]
mod win;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, IsIconic, IsZoomed, GA_ROOTOWNER,
};

use win::*;

const USAGE: &str = "\
winplace-capture - print the winplace command for a window's current placement

Usage:
  winplace-capture [--delay SECS]  Wait (default 5 s) while you click the window
                                   you want, then capture the active window
  winplace-capture --title TEXT    Capture windows whose title contains TEXT
  winplace-capture --exe NAME      Capture windows of a program (e.g. notepad)
  winplace-capture --list          Capture every normal window on screen

Each result is printed as a comment line (title and program) followed by
the command to paste into a shortcut or script.";

enum Mode {
    Pick(u64),
    Title(String),
    Exe(String),
    List,
}

fn main() {
    match run() {
        Ok(0) => {
            eprintln!("No matching windows found.");
            std::process::exit(1);
        }
        Ok(_) => {}
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
}

fn run() -> Result<usize, String> {
    let mode = parse_args()?;
    dpi_aware();

    let windows: Vec<HWND> = match &mode {
        Mode::Pick(delay) => {
            for s in (1..=*delay).rev() {
                eprint!("\rClick the window to capture... {s} ");
                let _ = std::io::stderr().flush();
                std::thread::sleep(Duration::from_secs(1));
            }
            eprintln!("\r{:40}", "");
            let fg = unsafe { GetForegroundWindow() };
            if fg.is_null() {
                return Err("No active window.".into());
            }
            vec![unsafe { GetAncestor(fg, GA_ROOTOWNER) }]
        }
        other => top_level_windows()
            .into_iter()
            .filter(|&h| is_candidate(h))
            .filter(|&h| match other {
                Mode::Title(t) => window_title(h).to_lowercase().contains(t),
                Mode::Exe(e) => process_exe_name(window_pid(h)).is_some_and(|n| {
                    n == *e || n.strip_suffix(".exe") == Some(e.as_str())
                }),
                _ => true,
            })
            .collect(),
    };

    let winplace = winplace_path();
    for (i, &h) in windows.iter().enumerate() {
        if i > 0 {
            println!();
        }
        print_command(h, &winplace);
    }
    Ok(windows.len())
}

fn parse_args() -> Result<Mode, String> {
    let mut it = std::env::args().skip(1);
    let mut mode = Mode::Pick(5);
    while let Some(a) = it.next() {
        let mut val = |n: &str| it.next().ok_or_else(|| format!("{n} needs a value"));
        mode = match a.as_str() {
            "--help" | "-h" | "/?" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--delay" => {
                let v = val("--delay")?;
                Mode::Pick(v.parse().map_err(|_| format!("--delay: '{v}' is not a number"))?)
            }
            "--title" => Mode::Title(val("--title")?.to_lowercase()),
            "--exe" => Mode::Exe(val("--exe")?.to_lowercase()),
            "--list" => Mode::List,
            _ => return Err(format!("Unknown argument {a}\n\n{USAGE}")),
        };
    }
    Ok(mode)
}

fn print_command(hwnd: HWND, winplace: &Path) {
    let title = window_title(hwnd);
    let exe = process_exe_path(window_pid(hwnd));
    let exe_disp = exe.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "?".into());
    println!("# {title}  [{exe_disp}]");

    if unsafe { IsIconic(hwnd) } != 0 {
        println!("# note: window is minimized; restore it and capture again");
        return;
    }

    // Maximized: name the monitor by the top-left of its work area and let
    // the app keep its own un-maximized size.
    let placement = if unsafe { IsZoomed(hwnd) } != 0 {
        let wa = work_area(monitor_of(hwnd));
        format!("--x {} --y {} --maximize", wa.left, wa.top)
    } else {
        let Some(r) = frame_rect(hwnd) else {
            println!("# could not read window position");
            return;
        };
        format!(
            "--x {} --y {} --width {} --height {}",
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        )
    };

    let mut program = exe_disp.clone();
    let mut extra = String::new();
    let lower = exe_disp.to_lowercase();
    if lower.ends_with("\\applicationframehost.exe") {
        // Store/UWP apps are hosted; the host cannot be launched directly.
        println!("# note: Store app - replace PROGRAM with the app's launch command");
        program = "PROGRAM".into();
        extra = format!(" --title {}", quote(&title));
    } else if lower.contains("\\windowsapps\\") {
        // Packaged apps live in a versioned, locked folder; their alias in
        // %LOCALAPPDATA%\Microsoft\WindowsApps launches them by file name.
        if let Some(name) = exe.as_ref().and_then(|p| p.file_name()) {
            program = name.to_string_lossy().into_owned();
        }
    }

    println!(
        "{} {placement}{extra} -- {}",
        quote(&winplace.display().to_string()),
        quote(&program),
    );
}

/// winplace.exe from the same folder as this program.
fn winplace_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("winplace.exe")))
        .unwrap_or_else(|| PathBuf::from("winplace.exe"))
}

fn quote(s: &str) -> String {
    if s.contains([' ', '\t', '&', '(', ')']) || s.is_empty() {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}
