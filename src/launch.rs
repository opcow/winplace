//! winplace: launch a program and put its main window at a fixed position and size.
//!
//! Usage:
//!   winplace --x 100 --y 50 --width 1280 --height 800 [options] -- <program> [args...]
//!
//! Built as a GUI-subsystem app so no console flashes when it is run from a
//! shortcut; errors and help are shown in a message box. winplace-menu.exe
//! includes this too, and runs it when it is named winplace.exe: one file to
//! install.

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindow, IsZoomed, MessageBoxW, SetWindowPos, ShowWindow, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, SWP_NOACTIVATE, SWP_NOZORDER, SW_MAXIMIZE, SW_RESTORE,
};

use crate::win::*;

const USAGE: &str = "\
winplace - launch a program and place its window

Usage:
  winplace --x X --y Y [--width W --height H] [options] -- PROGRAM [ARGS...]

Placement (physical pixels, virtual-desktop coordinates):
  --x, --y           Top-left corner of the window (required)
  --width, --height  Window size (omit both to keep the app's size)
  --maximize         Maximize the window on the monitor that contains --x/--y.
                     --x/--y/--width/--height then give the size and place it
                     returns to when un-maximized (kept on that monitor)

Options:
  --title TEXT       Pick the window whose title contains TEXT instead of
                     matching by process (for launchers / single-instance apps)
  --exe NAME         The window belongs to program NAME (e.g. Discord.exe), not
                     to PROGRAM: for launchers that start the real app and exit
  --timeout SECS     How long to wait for the window to appear (default 20)
  --settle MS        Keep re-applying the placement for this long after the
                     window appears, in case the app moves itself (default 2000)
  --quiet            Show no message on errors, such as no window appearing
                     (for programs started with Windows)
  --no-frame-fix     Position the raw window rect, including Windows 10/11's
                     invisible resize borders, instead of the visible frame
  --help             Show this message

To get the numbers for a window that is already where you want it, run
winplace-capture from a terminal.

Example:
  winplace --x 0 --y 0 --width 1920 --height 1040 -- \"C:\\Program Files\\App\\app.exe\" --some-arg";

struct Opts {
    x: i32,
    y: i32,
    size: Option<(i32, i32)>,
    title: Option<String>,
    exe: Option<String>,
    timeout: Duration,
    settle: Duration,
    frame_fix: bool,
    maximize: bool,
    program: OsString,
    args: Vec<OsString>,
}

pub fn main() {
    if let Err(msg) = run() {
        let quiet = std::env::args().skip(1).take_while(|a| a != "--").any(|a| a == "--quiet");
        if !quiet {
            message_box(&msg, true);
        }
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let opts = parse_args()?;
    dpi_aware();

    let before: HashSet<isize> = top_level_windows().into_iter().map(|h| h as isize).collect();
    let exe_name = opts.exe.clone().or_else(|| {
        Path::new(&opts.program)
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
    });

    let mut child = Command::new(&opts.program)
        .args(&opts.args)
        .spawn()
        .map_err(|e| format!("Could not start {}:\n{e}", opts.program.to_string_lossy()))?;

    let hwnd = wait_for_window(&opts, &mut child, exe_name.as_deref(), &before).ok_or_else(|| {
        format!(
            "No window appeared for {} within {} s.\n\nIf the program hands off to another process, try --title.",
            opts.program.to_string_lossy(),
            opts.timeout.as_secs()
        )
    })?;

    // Apply, then keep enforcing for the settle period: many apps restore their
    // own saved position a moment after the window first shows.
    let target = place(hwnd, &opts);
    let settle_end = Instant::now() + opts.settle;
    while Instant::now() < settle_end {
        std::thread::sleep(Duration::from_millis(100));
        if unsafe { IsWindow(hwnd) } == 0 {
            break;
        }
        let ok = if opts.maximize {
            (unsafe { IsZoomed(hwnd) } != 0) && monitor_of(hwnd) == monitor_at(opts.x, opts.y)
        } else {
            window_rect(hwnd).is_some_and(|r| {
                (r.left, r.top, r.right, r.bottom)
                    == (target.left, target.top, target.right, target.bottom)
            })
        };
        if !ok {
            place(hwnd, &opts);
        }
    }
    Ok(())
}

fn parse_args() -> Result<Opts, String> {
    let mut x = None;
    let mut y = None;
    let mut w = None;
    let mut h = None;
    let mut title = None;
    let mut exe = None;
    let mut timeout = 20u64;
    let mut settle = 2000u64;
    let mut frame_fix = true;
    let mut maximize = false;

    let mut it = std::env::args_os().skip(1);
    let mut rest: Vec<OsString> = Vec::new();

    while let Some(arg) = it.next() {
        let s = arg.to_string_lossy().into_owned();
        let mut val = |name: &str| -> Result<String, String> {
            it.next()
                .map(|v| v.to_string_lossy().into_owned())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        let num = |name: &str, v: String| -> Result<i64, String> {
            v.trim().parse::<i64>().map_err(|_| format!("{name}: '{v}' is not a number"))
        };
        match s.as_str() {
            "--help" | "-h" | "/?" => {
                message_box(USAGE, false);
                std::process::exit(0);
            }
            "--x" => x = Some(num("--x", val("--x")?)? as i32),
            "--y" => y = Some(num("--y", val("--y")?)? as i32),
            "--width" => w = Some(num("--width", val("--width")?)? as i32),
            "--height" => h = Some(num("--height", val("--height")?)? as i32),
            "--title" => title = Some(val("--title")?),
            "--exe" => {
                let mut e = val("--exe")?.to_lowercase();
                if !e.ends_with(".exe") {
                    e.push_str(".exe");
                }
                exe = Some(e);
            }
            "--timeout" => timeout = num("--timeout", val("--timeout")?)?.max(1) as u64,
            "--settle" => settle = num("--settle", val("--settle")?)?.max(0) as u64,
            "--no-frame-fix" => frame_fix = false,
            "--maximize" => maximize = true,
            "--quiet" => {} // read by main
            "--" => {
                rest.extend(it.by_ref());
                break;
            }
            _ if s.starts_with("--") => return Err(format!("Unknown option {s}\n\n{USAGE}")),
            _ => {
                rest.push(arg);
                rest.extend(it.by_ref());
                break;
            }
        }
    }

    let (Some(x), Some(y)) = (x, y) else {
        return Err(format!("--x and --y are required.\n\n{USAGE}"));
    };
    let size = match (w, h) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
        (None, None) => None,
        _ => return Err("Give both --width and --height (positive), or neither.".into()),
    };
    if rest.is_empty() {
        return Err(format!("No program given.\n\n{USAGE}"));
    }
    let program = rest.remove(0);

    Ok(Opts {
        x,
        y,
        size,
        title: title.map(|t| t.to_lowercase()),
        exe,
        timeout: Duration::from_secs(timeout),
        settle: Duration::from_millis(settle),
        frame_fix,
        maximize,
        program,
        args: rest,
    })
}

/// Poll until a suitable top-level window shows up.
fn wait_for_window(
    opts: &Opts,
    child: &mut std::process::Child,
    exe_name: Option<&str>,
    before: &HashSet<isize>,
) -> Option<HWND> {
    let pid = child.id();
    let deadline = Instant::now() + opts.timeout;
    while Instant::now() < deadline {
        // If the process we started has already exited, it most likely handed
        // off to an instance that was already running (single-instance apps
        // like Discord). Then the window to place is that instance's existing
        // window, so stop requiring a new one.
        let handed_off = matches!(child.try_wait(), Ok(Some(_)));

        let windows: Vec<HWND> = top_level_windows()
            .into_iter()
            .filter(|&h| is_candidate(h))
            .collect();

        let found = if let Some(t) = &opts.title {
            windows.iter().copied().find(|&h| window_title(h).to_lowercase().contains(t))
        } else {
            // 1) a window owned by the process we started;
            // 2) otherwise a *new* window from a process with the same exe name
            //    (covers apps that relaunch themselves as a child process);
            // 3) once the started process has exited, any window from a process
            //    with the same exe name, including one that was already open.
            //    Windows are listed front to back, so the one the app just
            //    brought forward comes first.
            windows.iter().copied().find(|&h| window_pid(h) == pid).or_else(|| {
                let exe = exe_name?;
                windows.iter().copied().find(|&h| {
                    (handed_off || !before.contains(&(h as isize)))
                        && process_exe_name(window_pid(h)).as_deref() == Some(exe)
                })
            })
        };
        if found.is_some() {
            return found;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// Move/resize the window. Returns the raw window rect we asked for.
fn place(hwnd: HWND, opts: &Opts) -> RECT {
    unsafe {
        if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
    }

    // Current size, measured the same way the target size is (visible frame
    // or raw rect), so keeping the app's size does not grow it by the borders.
    let cur = if opts.frame_fix { frame_rect(hwnd) } else { window_rect(hwnd) }.unwrap_or(EMPTY);
    let (mut w, mut h) = opts
        .size
        .unwrap_or((cur.right - cur.left, cur.bottom - cur.top));
    let (mut x, mut y) = (opts.x, opts.y);

    if opts.maximize {
        // Windows maximizes onto the monitor holding most of the window, so
        // first fit the restored window entirely inside the target monitor.
        let work = work_area(monitor_at(opts.x, opts.y));
        w = w.min(work.right - work.left);
        h = h.min(work.bottom - work.top);
        x = x.clamp(work.left, work.right - w);
        y = y.clamp(work.top, work.bottom - h);
    }

    // Windows 10/11 windows have invisible resize borders that are part of the
    // window rect. Expand the target by those margins so the *visible* frame
    // lands exactly on the requested rectangle.
    let (ml, mt, mr, mb) = if opts.frame_fix { invisible_margins(hwnd) } else { (0, 0, 0, 0) };
    let target = RECT {
        left: x - ml,
        top: y - mt,
        right: x + w + mr,
        bottom: y + h + mb,
    };

    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            target.left,
            target.top,
            target.right - target.left,
            target.bottom - target.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        if opts.maximize {
            ShowWindow(hwnd, SW_MAXIMIZE);
        }
    }
    target
}

fn invisible_margins(hwnd: HWND) -> (i32, i32, i32, i32) {
    let (Some(rect), Some(frame)) = (window_rect(hwnd), frame_rect(hwnd)) else {
        return (0, 0, 0, 0);
    };
    (
        frame.left - rect.left,
        frame.top - rect.top,
        rect.right - frame.right,
        rect.bottom - frame.bottom,
    )
}

fn message_box(text: &str, error: bool) {
    let wide = |s: &str| -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    };
    let text = wide(text);
    let caption = wide("winplace");
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_OK | icon) };
}
