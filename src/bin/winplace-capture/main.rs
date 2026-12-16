//! winplace-capture: print the winplace command that reproduces a window's
//! current position and size, and optionally save it as a shortcut that can be
//! pinned to the taskbar.

#[path = "../../capture.rs"]
mod capture;
#[path = "../../shell.rs"]
mod shell;
#[path = "../../win.rs"]
mod win;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow, GA_ROOTOWNER};

use capture::{Capture, Overrides, app_link, capture, quote, winplace_path};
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
struct Opts {
    ov: Overrides,
    shortcut: Option<String>,
    force: bool,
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
    let (select, opts) = parse_args()?;
    dpi_aware();
    shell::com_init();

    let windows = select_windows(&select)?;
    if windows.is_empty() {
        return Err("No matching windows found.".into());
    }
    if opts.shortcut.is_some() && windows.len() > 1 {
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
        let exe_path = process_exe_path(window_pid(h));
        let exe_disp = exe_path.as_ref().map(|p| p.display().to_string()).unwrap_or("?".into());
        // The app's own Start menu shortcut; the menu is scanned once, when needed.
        let link = exe_path.as_deref().and_then(|p| {
            let all = links.get_or_insert_with(|| {
                shell::start_menu_links().iter().filter_map(|p| shell::read_link(p)).collect()
            });
            app_link(all, p)
        });
        println!("# {}  [{exe_disp}]", window_title(h));
        let c = match capture(h, &opts.ov, link) {
            Ok(c) => c,
            Err(e) => {
                println!("# note: {e}");
                continue;
            }
        };
        for n in &c.notes {
            println!("# note: {n}");
        }
        println!("{} {}", quote(&winplace.display().to_string()), c.winplace_args);

        if let Some(name) = &opts.shortcut {
            make_shortcut(name, &c, &winplace, opts.force)?;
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

fn parse_args() -> Result<(Select, Opts), String> {
    let mut it = std::env::args().skip(1);
    let mut select = Select::Pick(5);
    let mut opts = Opts::default();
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
            "--shortcut" => opts.shortcut = Some(val("--shortcut")?),
            "--force" => opts.force = true,
            "--program" => opts.ov.program = Some(val("--program")?),
            "--args" => opts.ov.args = Some(val("--args")?),
            "--aumid" => opts.ov.aumid = Some(val("--aumid")?),
            "--icon" => {
                let v = val("--icon")?;
                opts.ov.icon = Some(match v.rsplit_once(',') {
                    Some((p, n)) if n.trim().parse::<i32>().is_ok() => {
                        (p.to_string(), n.trim().parse().unwrap())
                    }
                    _ => (v, 0),
                });
            }
            _ => return Err(format!("Unknown argument {a}\n\n{USAGE}")),
        }
    }
    Ok((select, opts))
}
