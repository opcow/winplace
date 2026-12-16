//! winplace-menu: the winplace icon in the notification area, and the
//! right-click menu items of shortcuts.
//!
//!   winplace-menu                  start the icon (or open its menu; asks to set up the first time)
//!   winplace-menu --install        set up: menu items, start with Windows, start the icon
//!   winplace-menu --uninstall      remove all that
//!   winplace-menu --place LNK      place the window of the shortcut's app
//!   winplace-menu --undo LNK       put the shortcut's app's shortcuts back

#![windows_subsystem = "windows"]

#[path = "../../capture.rs"]
mod capture;
#[path = "../../icon.rs"]
mod icon;
#[path = "../../launch.rs"]
mod launch;
#[path = "../../shell.rs"]
mod shell;
#[path = "../../win.rs"]
mod win;

mod apps;
mod picker;
mod setup;
mod startup;
mod tray;
mod util;

use std::path::Path;

use util::*;

const USAGE: &str = "\
winplace-menu - the winplace icon in the notification area

  winplace-menu                Start the icon, or open its menu if it is running.
                               Run from anywhere else, it offers to install itself
  winplace-menu --install      Install for this user (in %LOCALAPPDATA%\\Programs\\winplace):
                               the icon, started with Windows, and the
                               right-click menu items of shortcuts
  winplace-menu --uninstall    Put placed apps back and remove winplace
  winplace-menu --place LNK    Place the window of the shortcut's app
  winplace-menu --undo LNK     Put the shortcuts of that app back the way they were
  winplace-menu --quit         Close the icon";

fn main() {
    // Installed a second time as winplace.exe, it is winplace itself.
    let me = std::env::current_exe().ok();
    if me.as_deref().and_then(Path::file_stem).is_some_and(|s| s.eq_ignore_ascii_case("winplace")) {
        launch::main();
        return;
    }
    win::dpi_aware();
    shell::com_init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match a.as_slice() {
        [] => setup::start(),
        ["--tray"] => std::process::exit(tray::run(false)),
        ["--tray", "--welcome"] => std::process::exit(tray::run(true)),
        ["--install"] => setup::install(),
        ["--uninstall"] => setup::uninstall(false),
        ["--uninstall", "--quiet"] => setup::uninstall(true),
        ["--quit"] => {
            tray::quit_running();
            Ok(None)
        }
        ["--place" | "--save", lnk] => apps::place_shortcut(Path::new(lnk)),
        ["--undo" | "--restore", lnk] => apps::undo_shortcut(Path::new(lnk)),
        // Run by this program itself, as administrator, for shortcuts shared by all users.
        // It shows nothing: the exit code tells the caller which changes failed.
        ["--elevated", ops @ ..] => std::process::exit(apps::run_admin_ops(ops) as i32),
        ["--help" | "-h" | "/?"] => Ok(Some(USAGE.into())),
        _ => Err(USAGE.into()),
    };
    std::process::exit(show(result));
}
