//! Installing, updating and uninstalling. winplace keeps itself in
//! %LOCALAPPDATA%\Programs\winplace, for the current user only: run from
//! anywhere else (a download), it copies itself there, twice: as
//! winplace-menu.exe and as winplace.exe, which placed shortcuts start.
//! Settings > Apps lists it, and uninstalling puts placed apps back first.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, MB_ICONINFORMATION};

use crate::apps;
use crate::capture::winplace_path;
use crate::tray;
use crate::util::*;

const MENU_KEY: &str = r"Software\Classes\lnkfile\shell";
const PLACE_VERB: &str = "winplace.save";
const UNDO_VERB: &str = "winplace.restore";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\winplace";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const FILES: [&str; 2] = ["winplace-menu.exe", "winplace.exe"];

/// Where winplace is installed.
pub fn install_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set.")?;
    Ok(PathBuf::from(base).join(r"Programs\winplace"))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    norm(a).as_os_str().eq_ignore_ascii_case(norm(b).as_os_str())
}

/// Is this the installed copy?
fn running_installed() -> bool {
    let (Ok(exe), Ok(dir)) = (std::env::current_exe(), install_dir()) else { return false };
    exe.parent().is_some_and(|d| same_dir(d, &dir))
}

/// Are the right-click menu items there (from any copy)?
fn registered() -> bool {
    reg_get(&format!(r"{MENU_KEY}\{PLACE_VERB}\command"), "").is_some()
}

/// Started with no arguments (double-clicked): the installed copy starts the
/// icon; any other copy offers to install or update.
pub fn start() -> Outcome {
    if running_installed() && registered() {
        std::process::exit(tray::run(false));
    }
    let question = match reg_get(UNINSTALL_KEY, "DisplayVersion") {
        Some(old) if running_installed() || old == VERSION => {
            format!("winplace {VERSION} is installed already. Set it up again?")
        }
        Some(old) => format!("Update winplace from version {old} to {VERSION}?"),
        None => "Install winplace?\n\n\
                 It adds an icon to the notification area for placing windows, started with Windows, \
                 and items to the right-click menu of shortcuts. It is installed for you only, \
                 and needs no administrator rights."
            .into(),
    };
    if ask_yes_no(&question) { install() } else { Ok(None) }
}

/// Copy this program into the install folder, then set up from there.
pub fn install() -> Outcome {
    if !running_installed() {
        let dir = install_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}:\n{e}", dir.display()))?;
        tray::quit_and_wait();
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        for name in FILES {
            replace_file(&me, &dir.join(name))?;
        }
        // The installed copy shows the result; let it come to the front.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        shell_open(&dir.join(FILES[0]), Some("--install"))?;
        return Ok(None);
    }
    register()
}

/// Put `from` at `to`. A copy of winplace.exe may be running (a placed app
/// starting); Windows lets a running program be renamed, though not replaced.
fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::copy(from, to).is_ok() {
        return Ok(());
    }
    let err = |e: std::io::Error| format!("Cannot write {}:\n{e}", to.display());
    let old = (0..20)
        .map(|i| to.with_extension(format!("old{i}")))
        .find(|o| !o.exists() || std::fs::remove_file(o).is_ok())
        .ok_or_else(|| format!("Cannot replace {}.", to.display()))?;
    std::fs::rename(to, &old).map_err(err)?;
    std::fs::copy(from, to).map(|_| ()).map_err(err)
}

/// Copies left by replace_file, once nothing runs them.
fn remove_old_copies(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if name.starts_with("winplace") && name.contains(".old") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Set up this copy: menu items, start with Windows, Settings > Apps, the icon.
fn register() -> Outcome {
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
    tray::set_startup(true)?;

    let dir = exe.parent().unwrap_or(Path::new(""));
    let size_kb = std::fs::metadata(&exe).map(|m| (m.len() * 2 / 1024) as u32).unwrap_or(0);
    reg_set(UNINSTALL_KEY, "DisplayName", "winplace")?;
    reg_set(UNINSTALL_KEY, "DisplayVersion", VERSION)?;
    reg_set(UNINSTALL_KEY, "Publisher", "winplace")?;
    reg_set(UNINSTALL_KEY, "DisplayIcon", &format!("{exe_s},0"))?;
    reg_set(UNINSTALL_KEY, "InstallLocation", &dir.display().to_string())?;
    reg_set(UNINSTALL_KEY, "UninstallString", &format!("\"{exe_s}\" --uninstall"))?;
    reg_set(UNINSTALL_KEY, "QuietUninstallString", &format!("\"{exe_s}\" --uninstall --quiet"))?;
    reg_set_dword(UNINSTALL_KEY, "NoModify", 1)?;
    reg_set_dword(UNINSTALL_KEY, "NoRepair", 1)?;
    reg_set_dword(UNINSTALL_KEY, "EstimatedSize", size_kb)?;

    apps::forget_all_old_jump_lists();
    remove_old_copies(dir);
    // Placed apps that use a copy of winplace.exe elsewhere (an older
    // install) now use this one, so the other copy can go.
    let (old_dirs, moved, failed) = apps::retarget(&winplace_path());

    if !tray::is_running() {
        shell_open(&exe, Some("--tray --welcome"))?;
    }
    let mut msg = format!(
        "winplace {VERSION} is installed.\n\n\
         Its icon is in the notification area, by the clock. Click it and choose Place a window, \
         then click the window and put it where you want it. Its app opens it there from then on.\n\n\
         If you don't see the icon, it is behind the ^ arrow: drag it onto the taskbar to keep it in view.\n\n\
         You can also right-click a shortcut and choose Place window (winplace), under Show more options.\n\n\
         To remove winplace, uninstall it in Settings > Apps > Installed apps."
    );
    if moved > 0 || !failed.is_empty() {
        let n = if moved == 1 { "1 shortcut or startup entry".into() } else { format!("{moved} shortcuts and startup entries") };
        msg.push_str(&format!("\n\nPlaced apps now use the installed copy ({n} updated)."));
        for (l, e) in &failed {
            msg.push_str(&format!("\n    Not updated: {l}: {e}"));
        }
    }
    let old_dirs: Vec<_> = old_dirs.iter().filter(|d| d.join("winplace.exe").exists()).collect();
    if failed.is_empty() && !old_dirs.is_empty() {
        let list: Vec<String> = old_dirs.iter().map(|d| format!("    {}", d.display())).collect();
        msg.push_str(&format!(
            "\n\nThe winplace.exe and winplace-menu.exe in this folder are no longer used, and you can delete them:\n{}",
            list.join("\n")
        ));
    }
    Ok(Some(msg))
}

/// Put placed apps back, remove everything winplace added, and delete the
/// installed files.
pub fn uninstall(quiet: bool) -> Outcome {
    let (done, failed) = apps::undo_all();
    if !failed.is_empty() && !quiet {
        let list: Vec<String> = failed.iter().map(|(l, e)| format!("    {l}: {e}")).collect();
        let q = format!(
            "These could not be put back the way they were before winplace:\n{}\n\n\
             Uninstall anyway? They will not work without winplace.",
            list.join("\n")
        );
        if !ask_yes_no(&q) {
            return Err(String::new());
        }
    }
    for verb in [PLACE_VERB, UNDO_VERB] {
        reg_delete_tree(&format!(r"{MENU_KEY}\{verb}"));
    }
    tray::set_startup(false)?;
    tray::quit_and_wait();
    apps::forget_all_old_jump_lists();
    reg_delete_tree(UNINSTALL_KEY);
    if failed.is_empty() {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            let _ = std::fs::remove_dir_all(PathBuf::from(base).join("winplace"));
        }
    }

    let mut msg = "winplace is uninstalled.".to_string();
    if !done.is_empty() {
        msg.push_str("\n\nPut back the way they were before winplace:");
        for l in &done {
            msg.push_str(&format!("\n    {l}"));
        }
    }
    if !quiet {
        message_box(&msg, MB_ICONINFORMATION);
    }
    if running_installed() {
        delete_install_folder_after_exit()?;
    }
    Ok(None)
}

/// A running program cannot delete itself: a hidden command prompt does it a
/// moment after this one exits.
fn delete_install_folder_after_exit() -> Result<(), String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dir = install_dir()?;
    let d = dir.display();
    let files: Vec<String> = FILES.iter().map(|f| format!("\"{d}\\{f}\"")).collect();
    let script = format!(
        "ping -n 3 127.0.0.1 >nul & del /f /q {} \"{d}\\winplace*.old*\" & rd \"{d}\"",
        files.join(" ")
    );
    std::process::Command::new("cmd.exe")
        .raw_arg(format!("/d /c \"{script}\""))
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Cannot remove {d}: {e}"))
}
