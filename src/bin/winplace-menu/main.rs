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
#[path = "../../shell.rs"]
mod shell;
#[path = "../../win.rs"]
mod win;

mod apps;
mod picker;
mod startup;
mod tray;
mod util;

use std::path::Path;

use util::*;

const USAGE: &str = "\
winplace-menu - the winplace icon in the notification area

  winplace-menu                Start the icon, or open its menu if it is running
  winplace-menu --install      Set up: the icon (started with Windows) and the
                               right-click menu items of shortcuts
  winplace-menu --uninstall    Remove them
  winplace-menu --place LNK    Place the window of the shortcut's app
  winplace-menu --undo LNK     Put the shortcuts of that app back the way they were
  winplace-menu --quit         Close the icon";

const MENU_KEY: &str = r"Software\Classes\lnkfile\shell";
const PLACE_VERB: &str = "winplace.save";
const UNDO_VERB: &str = "winplace.restore";

fn main() {
    win::dpi_aware();
    shell::com_init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match a.as_slice() {
        [] => {
            if installed() {
                std::process::exit(tray::run(false));
            } else if ask_yes_no(
                "Set up winplace?\n\nIt adds an icon to the notification area for placing windows, \
                 started with Windows, and items to the right-click menu of shortcuts.",
            ) {
                install()
            } else {
                Ok(None)
            }
        }
        ["--tray"] => std::process::exit(tray::run(false)),
        ["--tray", "--welcome"] => std::process::exit(tray::run(true)),
        ["--install"] => install(),
        ["--uninstall"] => uninstall(),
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

fn installed() -> bool {
    reg_get(&format!(r"{MENU_KEY}\{PLACE_VERB}\command"), "").is_some()
}

fn install() -> Outcome {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_s = exe.display().to_string();
    let verbs = [
        (PLACE_VERB, "Place window (winplace)", "--place"),
        (UNDO_VERB, "Undo placement (winplace)", "--undo"),
    ];
    for (verb, label, flag) in verbs {
        let key = format!(r"{MENU_KEY}\{verb}");
        reg_set(&key, "MUIVerb", label)?;
        reg_set(&key, "MultiSelectModel", "Single")?;
        reg_set(&format!(r"{key}\command"), "", &format!("\"{exe_s}\" {flag} \"%1\""))?;
    }
    apps::forget_all_old_jump_lists();
    tray::set_startup(true)?;
    if !tray::is_running() {
        shell_open(&exe, Some("--tray --welcome"))?;
    }
    Ok(Some(
        "winplace is set up.\n\n\
         Its icon is in the notification area, by the clock. Click it and choose Place a window, \
         then click the window and put it where you want it. Its app opens it there from then on.\n\n\
         If you don't see the icon, it is behind the ^ arrow: drag it onto the taskbar to keep it in view.\n\n\
         You can also right-click a shortcut and choose Place window (winplace), under Show more options.\n\n\
         Keep winplace-menu.exe and winplace.exe in this folder, or run --install again after moving them."
            .into(),
    ))
}

fn uninstall() -> Outcome {
    for verb in [PLACE_VERB, UNDO_VERB] {
        reg_delete_tree(&format!(r"{MENU_KEY}\{verb}"));
    }
    tray::set_startup(false)?;
    tray::quit_running();
    apps::forget_all_old_jump_lists();
    Ok(Some(
        "Removed the winplace icon and the right-click menu items.\n\n\
         Placed apps still open where you put them. To put their shortcuts back, \
         run winplace-menu again and choose Undo for each app first."
            .into(),
    ))
}
