//! winplace-capture: print the winplace command that reproduces a window's
//! current position and size, and optionally save it as a shortcut that can be
//! pinned to the taskbar.

#[path = "../../win.rs"]
mod win;
mod shell;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, IsIconic, IsZoomed, GA_ROOTOWNER,
};

use shell::LinkInfo;
use win::*;

const USAGE: &str = "\
winplace-capture - print the winplace command for a window's current placement

Choosing the window:
  winplace-capture [--delay SECS]  Wait (default 5 s) while you click the window
                                   you want, then capture the active window
  winplace-capture --title TEXT    Windows whose title contains TEXT
  winplace-capture --exe NAME      Windows of a program (e.g. discord)
  winplace-capture --list          Every normal window on screen

Making a shortcut (one window only):
  --shortcut NAME    Save the command as a shortcut named NAME in your Start
                     menu (or give a full path ending in .lnk). It gets the
                     app's icon and taskbar ID, so when pinned it shares one
                     taskbar button with the app's windows
  --force            Overwrite an existing shortcut

Adjusting the command:
  --program PATH     Launch PATH instead of the detected program
  --args \"ARGS\"      Extra arguments for the program
  --icon PATH[,N]    Icon for the shortcut
  --aumid ID         Taskbar ID for the shortcut

Each result is printed as a comment line (title and program) followed by
the command to paste into a shortcut or script.";

enum Select {
    Pick(u64),
    Title(String),
    Exe(String),
    List,
}

#[derive(Default)]
struct Overrides {
    program: Option<String>,
    args: Option<String>,
    icon: Option<(String, i32)>,
    aumid: Option<String>,
    shortcut: Option<String>,
    force: bool,
}

/// Everything needed to print the command and write the shortcut.
struct Capture {
    title: String,
    exe_path: Option<PathBuf>,
    notes: Vec<String>,
    /// Arguments for winplace.exe, already quoted.
    winplace_args: String,
    program: String,
    aumid: Option<String>,
    icon: Option<(String, i32)>,
}

fn main() {
    match run() {
        Ok(()) => {}
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

fn run() -> Result<(), String> {
    let (select, ov) = parse_args()?;
    dpi_aware();
    shell::com_init();

    let windows = select_windows(&select)?;
    if windows.is_empty() {
        return Err("No matching windows found.".into());
    }
    if ov.shortcut.is_some() && windows.len() > 1 {
        let mut msg = format!(
            "--shortcut needs exactly one window, but {} match. Narrow it down with --title:\n",
            windows.len()
        );
        for &h in &windows {
            msg.push_str(&format!("  {}\n", window_title(h)));
        }
        return Err(msg);
    }

    let winplace = winplace_path();
    let mut links: Option<Vec<LinkInfo>> = None;
    for (i, &h) in windows.iter().enumerate() {
        if i > 0 {
            println!();
        }
        let Some(c) = capture(h, &ov, &mut links) else { continue };
        println!(
            "# {}  [{}]",
            c.title,
            c.exe_path.as_ref().map(|p| p.display().to_string()).unwrap_or("?".into())
        );
        for n in &c.notes {
            println!("# note: {n}");
        }
        println!("{} {}", quote(&winplace.display().to_string()), c.winplace_args);

        if let Some(name) = &ov.shortcut {
            make_shortcut(name, &c, &winplace, ov.force)?;
        }
    }
    Ok(())
}

fn select_windows(select: &Select) -> Result<Vec<HWND>, String> {
    Ok(match select {
        Select::Pick(delay) => {
            for s in (1..=*delay).rev() {
                eprint!("\rClick the window to capture... {s} ");
                let _ = std::io::stderr().flush();
                std::thread::sleep(Duration::from_secs(1));
            }
            eprint!("\r{:40}\r", "");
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
                Select::Title(t) => window_title(h).to_lowercase().contains(t),
                Select::Exe(e) => process_exe_name(window_pid(h))
                    .is_some_and(|n| n == *e || n.strip_suffix(".exe") == Some(e.as_str())),
                _ => true,
            })
            .collect(),
    })
}

fn capture(hwnd: HWND, ov: &Overrides, links: &mut Option<Vec<LinkInfo>>) -> Option<Capture> {
    let title = window_title(hwnd);
    let pid = window_pid(hwnd);
    let exe_path = process_exe_path(pid);
    let exe_disp = exe_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    let exe_name = exe_path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lower = exe_disp.to_lowercase();
    let mut notes = Vec::new();

    if unsafe { IsIconic(hwnd) } != 0 {
        println!("# {title}  [{exe_disp}]");
        println!("# note: window is minimized; restore it and capture again");
        return None;
    }

    // Placement.
    let placement = if unsafe { IsZoomed(hwnd) } != 0 {
        let wa = work_area(monitor_of(hwnd));
        format!("--x {} --y {} --maximize", wa.left, wa.top)
    } else {
        let r = frame_rect(hwnd)?;
        format!(
            "--x {} --y {} --width {} --height {}",
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        )
    };

    // The app's own Start menu shortcut, if it has one: the most reliable way
    // to launch it (it survives updates that move the exe) and to learn its
    // taskbar ID. Scanned once, only when needed.
    let lname = exe_name.to_lowercase();
    let found_link: Option<&LinkInfo> = if lname.is_empty() || lower.ends_with("\\applicationframehost.exe") {
        None
    } else {
        let all = links.get_or_insert_with(|| {
            shell::start_menu_links().iter().filter_map(|p| shell::read_link(p)).collect()
        });
        let matches = |l: &&LinkInfo| {
            let t = Path::new(&l.target)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            t != "winplace.exe"
                && (t == lname || l.args.to_lowercase().contains(&lname))
        };
        // Prefer a shortcut that carries a taskbar ID.
        all.iter()
            .filter(matches)
            .max_by_key(|l| (l.aumid.is_some(), l.target.eq_ignore_ascii_case(&exe_disp)))
    };

    // Taskbar ID.
    let aumid = ov
        .aumid
        .clone()
        .or_else(|| shell::window_aumid(hwnd as isize))
        .or_else(|| shell::package_aumid(pid))
        .or_else(|| found_link.and_then(|l| l.aumid.clone()));

    // What to launch.
    let mut extra = String::new();
    let mut prog_args = String::new();
    let program = if let Some(p) = &ov.program {
        if !p.to_lowercase().ends_with(&lname) && !lname.is_empty() {
            extra = format!(" --exe {}", quote(&exe_name));
        }
        p.clone()
    } else if lower.ends_with("\\applicationframehost.exe") {
        // Store/UWP apps run inside a host process that cannot be launched;
        // start them through the shell by their ID and find them by title.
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
    } else if let Some(l) = found_link.filter(|l| Path::new(&l.target).exists()) {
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
        found_link
            .and_then(|l| l.icon.clone().or_else(|| Some((l.target.clone(), 0))))
            .filter(|(p, _)| Path::new(p).exists())
            .or_else(|| Path::new(&program).is_absolute().then(|| (program.clone(), 0)))
            .or_else(|| (!exe_disp.is_empty()).then(|| (exe_disp.clone(), 0)))
    });

    let mut winplace_args = format!("{placement}{extra} -- {}", quote(&program));
    if !prog_args.is_empty() {
        winplace_args.push(' ');
        winplace_args.push_str(&prog_args);
    }

    Some(Capture {
        title,
        exe_path,
        notes,
        winplace_args,
        program,
        aumid,
        icon,
    })
}

fn make_shortcut(name: &str, c: &Capture, winplace: &Path, force: bool) -> Result<(), String> {
    let mut why_desktop = None;
    let file = if name.contains(['\\', '/']) {
        let mut p = PathBuf::from(name);
        if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            p.set_extension("lnk");
        }
        p
    } else {
        let start = shell::user_start_menu()
            .ok_or("Cannot find your Start menu folder.")?
            .join(format!("{name}.lnk"));
        // The Start menu shows one entry per taskbar ID: if the app's own
        // shortcut already has it, ours would be hidden there. Use the Desktop.
        match c.aumid.as_deref().and_then(|id| shell::start_menu_link_with_aumid(id, &start)) {
            Some(other) => {
                why_desktop = Some(other);
                shell::desktop()
                    .ok_or("Cannot find your Desktop folder.")?
                    .join(format!("{name}.lnk"))
            }
            None => start,
        }
    };
    let in_start_menu = shell::user_start_menu().is_some_and(|s| file.starts_with(s));
    if file.exists() && !force {
        return Err(format!("{} already exists. Use --force to replace it.", file.display()));
    }
    if !winplace.exists() {
        return Err(format!(
            "{} not found: keep winplace.exe next to winplace-capture.exe.",
            winplace.display()
        ));
    }

    let workdir = Path::new(&c.program)
        .is_absolute()
        .then(|| Path::new(&c.program).parent().map(|d| d.display().to_string()))
        .flatten();
    let description = format!("Start {} with winplace", c.title);
    shell::write_link(
        &file,
        &shell::NewLink {
            target: &winplace.display().to_string(),
            args: &c.winplace_args,
            workdir: workdir.as_deref(),
            icon: c.icon.as_ref().map(|(p, i)| (p.as_str(), *i)),
            aumid: c.aumid.as_deref(),
            description: &description,
        },
    )
    .map_err(|e| format!("Could not write {}: {e}", file.display()))?;

    println!();
    println!("Created shortcut: {}", file.display());
    match &c.aumid {
        Some(id) => println!("  taskbar ID: {id} (pin shares a button with the app's windows)"),
        None => println!(
            "  no taskbar ID found for this app: a pin will show as its own button\n  \
             next to the app's window (use --aumid ID if you know it)"
        ),
    }
    if let Some((p, i)) = &c.icon {
        println!("  icon: {p},{i}");
    }
    if let Some(other) = why_desktop {
        println!(
            "  saved to the Desktop, not the Start menu: Start shows one entry per\n  \
             taskbar ID, and {} already has this one",
            other.display()
        );
    }
    if in_start_menu {
        println!(
            "To pin it: open Start, search for \"{}\", right-click it, Pin to taskbar.",
            file.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default()
        );
    } else {
        println!(
            "To pin it: right-click the shortcut in File Explorer (or on the Desktop),\n\
             choose Show more options, then Pin to taskbar. You can delete the file afterwards."
        );
    }
    println!("If the app is already pinned, unpin that one first.");
    Ok(())
}

fn parse_args() -> Result<(Select, Overrides), String> {
    let mut it = std::env::args().skip(1);
    let mut select = Select::Pick(5);
    let mut ov = Overrides::default();
    while let Some(a) = it.next() {
        let mut val = |n: &str| it.next().ok_or_else(|| format!("{n} needs a value"));
        match a.as_str() {
            "--help" | "-h" | "/?" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--delay" => {
                let v = val("--delay")?;
                select =
                    Select::Pick(v.parse().map_err(|_| format!("--delay: '{v}' is not a number"))?);
            }
            "--title" => select = Select::Title(val("--title")?.to_lowercase()),
            "--exe" => select = Select::Exe(val("--exe")?.to_lowercase()),
            "--list" => select = Select::List,
            "--shortcut" => ov.shortcut = Some(val("--shortcut")?),
            "--force" => ov.force = true,
            "--program" => ov.program = Some(val("--program")?),
            "--args" => ov.args = Some(val("--args")?),
            "--aumid" => ov.aumid = Some(val("--aumid")?),
            "--icon" => {
                let v = val("--icon")?;
                ov.icon = Some(match v.rsplit_once(',') {
                    Some((p, n)) if n.trim().parse::<i32>().is_ok() => {
                        (p.to_string(), n.trim().parse().unwrap())
                    }
                    _ => (v, 0),
                });
            }
            _ => return Err(format!("Unknown argument {a}\n\n{USAGE}")),
        }
    }
    Ok((select, ov))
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
