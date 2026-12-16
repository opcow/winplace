//! Placing a window: finding the shortcuts that open its app, pointing them
//! at winplace, and putting them back.
//!
//! The shortcuts are rewritten in place: same file, name, icon and taskbar ID,
//! with winplace.exe as the target. Creating a second shortcut instead would
//! give the Start menu two entries with one taskbar ID, and it shows only one.
//! The originals are kept in %LOCALAPPDATA%\winplace\backups.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindow, SW_RESTORE, SetForegroundWindow, ShowWindow,
};

use crate::capture::{Overrides, capture, is_winplace, link_starts, quote, winplace_path};
use crate::shell::{self, LinkInfo};
use crate::startup::{self, RunKey, StartupEntry};
use crate::util::*;
use crate::win::*;

/// A shortcut, and what it started before winplace (the same, if unchanged).
#[derive(Clone)]
pub struct Shortcut {
    pub path: PathBuf,
    pub link: LinkInfo,
    pub original: LinkInfo,
}

/// Shortcuts read before, by path, with the file's modified time then.
/// Reading every Start menu shortcut takes most of a second; this keeps the
/// tray menu quick to open.
static CACHE: Mutex<Option<HashMap<PathBuf, (SystemTime, Option<Shortcut>)>>> = Mutex::new(None);

impl Shortcut {
    pub fn load(path: &Path) -> Option<Shortcut> {
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
        let mut cache = CACHE.lock().unwrap();
        let cache = cache.get_or_insert_with(HashMap::new);
        if let Some((t, s)) = cache.get(path) {
            if *t == mtime {
                return s.clone();
            }
        }
        let s = Self::read(path);
        cache.insert(path.to_path_buf(), (mtime, s.clone()));
        s
    }

    fn read(path: &Path) -> Option<Shortcut> {
        let link = shell::read_link(path)?;
        let original = if is_winplace(&link.target) {
            original_link(&link, &backup_path(path).ok()?).ok()?
        } else {
            link.clone()
        };
        Some(Shortcut { path: path.to_path_buf(), link, original })
    }

    pub fn placed(&self) -> bool {
        is_winplace(&self.link.target)
    }

    /// The name shown for it, without the " (placed)" winplace-capture adds.
    pub fn name(&self) -> String {
        let n = self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        n.strip_suffix(" (placed)").map(str::to_string).unwrap_or(n)
    }

    /// "Taskbar: Discord", "Start menu: Discord", ...
    pub fn label(&self) -> String {
        format!("{}: {}", self.location(), self.name())
    }

    fn location(&self) -> String {
        let p = self.path.display().to_string().to_lowercase();
        for (dir, name) in known_folders() {
            if p.starts_with(&dir.display().to_string().to_lowercase()) {
                return name.into();
            }
        }
        self.path.parent().map(|d| d.display().to_string()).unwrap_or_default()
    }

    /// Shortcuts of one app share a taskbar ID or, without one, a command.
    fn app_key(&self) -> String {
        match &self.original.aumid {
            Some(id) => id.to_lowercase(),
            None => format!("{}|{}", self.original.target.to_lowercase(), self.original.args),
        }
    }

    fn rank(&self) -> u8 {
        match self.location().as_str() {
            "Start menu" => 0,
            "Taskbar" => 1,
            "Desktop" => 2,
            _ => 3,
        }
    }
}

fn known_folders() -> Vec<(PathBuf, &'static str)> {
    let mut v = Vec::new();
    if let Some(a) = std::env::var_os("APPDATA").map(PathBuf::from) {
        v.push((a.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"), "Taskbar"));
        v.push((a.join(r"Microsoft\Windows\Start Menu"), "Start menu"));
    }
    if let Some(p) = std::env::var_os("ProgramData").map(PathBuf::from) {
        v.push((p.join(r"Microsoft\Windows\Start Menu"), "Start menu"));
    }
    if let Some(d) = shell::desktop() {
        v.push((d, "Desktop"));
    }
    if let Some(p) = std::env::var_os("PUBLIC").map(PathBuf::from) {
        v.push((p.join("Desktop"), "Desktop"));
    }
    v
}

/// Every shortcut winplace looks at: Start menu, taskbar pins and desktops.
fn all_shortcut_paths() -> Vec<PathBuf> {
    let mut out = shell::pinned_links();
    out.extend(shell::start_menu_links());
    for (dir, name) in known_folders() {
        if name == "Desktop" {
            if let Ok(rd) = std::fs::read_dir(dir) {
                out.extend(
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))),
                );
            }
        }
    }
    out
}

/// An app with placed shortcuts or startup entries (at least one of either).
pub struct App {
    pub name: String,
    pub shortcuts: Vec<Shortcut>,
    pub startup: Vec<StartupEntry>,
}

impl App {
    /// Where it opens, e.g. "686 x 513 at 217, 160".
    pub fn placement(&self) -> String {
        match self.shortcuts.first() {
            Some(s) => describe(&s.link.args),
            None => self.startup.first().map(|e| describe(&e.command)).unwrap_or_default(),
        }
    }

    /// The shortcut to start it with: the Start menu's, else any.
    pub fn main_shortcut(&self) -> Option<&Shortcut> {
        self.shortcuts.iter().min_by_key(|s| s.rank())
    }

    /// What winplace changed for it, as shown to the user.
    pub fn labels(&self) -> Vec<String> {
        self.shortcuts.iter().map(Shortcut::label).chain(self.startup.iter().map(StartupEntry::label)).collect()
    }

    /// Start the app (placed).
    pub fn open(&self) -> Outcome {
        match (self.main_shortcut(), self.startup.first()) {
            (Some(s), _) => shell_open(&s.path, None)?,
            (None, Some(e)) => e.run()?,
            (None, None) => {}
        }
        Ok(None)
    }
}

/// Do two commands start the same thing?
fn same_command(a: &LinkInfo, b: &LinkInfo) -> bool {
    let words = |s: &str| split_args(s).into_iter().map(|w| w.to_lowercase()).collect::<Vec<_>>();
    a.target.eq_ignore_ascii_case(&b.target) && words(&a.args) == words(&b.args)
}

/// The apps with placed shortcuts or startup entries, by name.
pub fn placed_apps() -> Vec<App> {
    let mut out = placed_shortcut_apps();
    for e in startup::all().into_iter().filter(StartupEntry::placed) {
        match out.iter_mut().find(|a| a.shortcuts.iter().any(|s| same_command(&s.original, &e.original))) {
            Some(a) => a.startup.push(e),
            None => out.push(App { name: e.name.clone(), shortcuts: Vec::new(), startup: vec![e] }),
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn placed_shortcut_apps() -> Vec<App> {
    let mut apps: Vec<(String, Vec<Shortcut>)> = Vec::new();
    for p in all_shortcut_paths() {
        let Some(s) = Shortcut::load(&p).filter(Shortcut::placed) else { continue };
        let key = s.app_key();
        match apps.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(s),
            None => apps.push((key, vec![s])),
        }
    }
    apps.into_iter()
        .map(|(_, mut shortcuts)| {
            shortcuts.sort_by_key(Shortcut::rank);
            App { name: shortcuts[0].name(), shortcuts, startup: Vec::new() }
        })
        .collect()
}

/// winplace's arguments in words: "686 x 513 at 217, 160" or
/// "maximized on the monitor at 0, 0".
pub fn describe(winplace_args: &str) -> String {
    let w = split_args(winplace_args);
    let get = |name: &str| w.iter().position(|a| a == name).and_then(|i| w.get(i + 1)).cloned();
    let (x, y) = (get("--x").unwrap_or("?".into()), get("--y").unwrap_or("?".into()));
    if w.iter().take_while(|a| *a != "--").any(|a| a == "--maximize") {
        format!("maximized on the monitor at {x}, {y}")
    } else {
        let (wd, ht) = (get("--width").unwrap_or("?".into()), get("--height").unwrap_or("?".into()));
        format!("{wd} x {ht} at {x}, {y}")
    }
}

/// What a converted shortcut started before: the backup, or else the program
/// and arguments after "--" in winplace's command line.
pub fn original_link(current: &LinkInfo, backup: &Path) -> Result<LinkInfo, String> {
    if let Some(l) = shell::read_link(backup).filter(|l| !is_winplace(&l.target)) {
        return Ok(l);
    }
    let words = split_args(&current.args);
    let i = words.iter().position(|w| w == "--").ok_or("This winplace shortcut has no program.")?;
    let target = words.get(i + 1).cloned().ok_or("This winplace shortcut has no program.")?;
    let args: Vec<String> = words[i + 2..].iter().map(|w| quote_arg(w)).collect();
    Ok(LinkInfo { target, args: args.join(" "), icon: current.icon.clone(), aumid: current.aumid.clone() })
}

// ---------------------------------------------------------------- windows

/// The taskbar ID of a window, set on it or by its package.
fn window_id(hwnd: HWND) -> Option<String> {
    shell::window_aumid(hwnd as isize).or_else(|| shell::package_aumid(window_pid(hwnd)))
}

/// The shortcuts that open the app of this window: those with its taskbar ID,
/// or, if none has it, those that start its program.
pub fn shortcuts_for_window(hwnd: HWND) -> Vec<Shortcut> {
    let exe = process_exe_path(window_pid(hwnd));
    let exe_full = exe.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    let exe_name = exe
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let id = window_id(hwnd);
    let all: Vec<Shortcut> = all_shortcut_paths().iter().filter_map(|p| Shortcut::load(p)).collect();

    if let Some(id) = &id {
        let by_id: Vec<Shortcut> = all
            .iter()
            .filter(|s| s.original.aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(id)))
            .cloned()
            .collect();
        if !by_id.is_empty() {
            return by_id;
        }
    }
    if exe_name.is_empty() || exe_name == "explorer.exe" {
        return Vec::new();
    }
    all.into_iter()
        .filter(|s| {
            // A shortcut with another taskbar ID is another app (e.g. a web app).
            (id.is_none() || s.original.aumid.is_none())
                && (s.original.target.eq_ignore_ascii_case(&exe_full) || link_starts(&s.original, &exe_name))
        })
        .collect()
}

/// The frontmost window that belongs to the shortcut's app: same taskbar ID,
/// or a program the shortcut starts.
pub fn find_window(l: &LinkInfo) -> Option<HWND> {
    let target = l.target.to_lowercase();
    top_level_windows().into_iter().filter(|&h| is_candidate(h)).find(|&h| {
        if let Some(id) = &l.aumid {
            if window_id(h).is_some_and(|w| w.eq_ignore_ascii_case(id)) {
                return true;
            }
        }
        process_exe_path(window_pid(h)).is_some_and(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            // Explorer hosts too much (folders, the desktop) to match by program.
            name != "explorer.exe"
                && (p.display().to_string().to_lowercase() == target || link_starts(l, &name))
        })
    })
}

/// The startup entries that start the app of this window: those that run one
/// of its shortcuts' commands, or its program.
fn startup_for_window(hwnd: HWND, shortcuts: &[Shortcut]) -> Vec<StartupEntry> {
    let exe = process_exe_path(window_pid(hwnd));
    let exe_full = exe.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    let exe_name = exe
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let by_exe = !exe_name.is_empty() && exe_name != "explorer.exe";
    startup::all()
        .into_iter()
        .filter(|e| {
            let o = &e.original;
            // A launcher that names the program (Discord's Update.exe
            // --processStart Discord.exe) counts only from the app's own
            // folders: a program of the same name elsewhere is often an
            // installer or helper (Discord has one for all users).
            let dir = Path::new(&o.target).parent().map(|d| d.display().to_string().to_lowercase() + "\\");
            let near = dir.is_some_and(|d| {
                exe_full.to_lowercase().starts_with(&d)
                    || shortcuts.iter().any(|s| s.original.target.to_lowercase().starts_with(&d))
            });
            shortcuts.iter().any(|s| same_command(&s.original, o))
                || (by_exe && (o.target.eq_ignore_ascii_case(&exe_full) || (near && link_starts(o, &exe_name))))
        })
        .collect()
}

/// The app's window: open already, or opened now through the shortcut (or
/// the startup entry, if it has no shortcut).
fn find_or_open(app: &App) -> Result<HWND, String> {
    let original = match (app.main_shortcut(), app.startup.first()) {
        (Some(s), _) => &s.original,
        (None, Some(e)) => &e.original,
        (None, None) => return Err("Nothing to open.".into()),
    };
    if let Some(h) = find_window(original) {
        return Ok(h);
    }
    app.open()?;
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(h) = find_window(original) {
            // Let the app (or winplace) finish placing it first.
            std::thread::sleep(Duration::from_millis(1500));
            return Ok(find_window(original).unwrap_or(h));
        }
    }
    Err(format!("No window from \"{}\" appeared. Start the app yourself, then try again.", app.name))
}

fn merge(mut a: Vec<Shortcut>, b: Vec<Shortcut>) -> Vec<Shortcut> {
    for s in b {
        if !a.iter().any(|x| x.path.as_os_str().eq_ignore_ascii_case(s.path.as_os_str())) {
            a.push(s);
        }
    }
    a.sort_by_key(Shortcut::rank);
    a
}

// ---------------------------------------------------------------- place

/// Ask the user to put the window where they want it, then make every
/// shortcut and startup entry of its app open it there.
pub fn place(hwnd: HWND, extra: Vec<Shortcut>, extra_startup: Vec<StartupEntry>) -> Outcome {
    let title = window_title(hwnd);
    let (locked, shortcuts): (Vec<Shortcut>, Vec<Shortcut>) =
        merge(shortcuts_for_window(hwnd), extra).into_iter().partition(|s| locked(&s.path));
    let mut startup = startup_for_window(hwnd, &shortcuts);
    for e in extra_startup {
        if !startup.iter().any(|x| x.same(&e)) {
            startup.push(e);
        }
    }
    let (hidden, startup): (Vec<StartupEntry>, Vec<StartupEntry>) =
        startup.into_iter().partition(StartupEntry::starts_hidden);

    // Not changed, and why.
    let mut kept: Vec<(String, String)> = locked.iter().map(|s| (s.label(), "kept open by Windows".into())).collect();
    kept.extend(hidden.iter().map(|e| (e.label(), "starts the app without a window".into())));

    if shortcuts.is_empty() && startup.is_empty() {
        if !locked.is_empty() {
            return Err(format!(
                "Windows keeps the shortcuts of \"{title}\" open, so they cannot be changed:\n{}\n\n\
                 Pin the app to the taskbar (that makes a shortcut of your own), then try again.",
                locked.iter().map(|s| format!("    {}", s.label())).collect::<Vec<_>>().join("\n")
            ));
        }
        let exe = process_exe_name(window_pid(hwnd)).unwrap_or_default();
        return Err(format!(
            "winplace places a window by changing the shortcuts that open its app, and found \
             none for \"{title}\" ({exe}) in Start, on the taskbar or on the desktop.\n\n\
             Pin the app to the taskbar, then try again."
        ));
    }
    let winplace = winplace_path();
    if !winplace.exists() {
        return Err(format!("{} not found: keep winplace.exe next to winplace-menu.exe.", winplace.display()));
    }

    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    let list: Vec<String> = shortcuts
        .iter()
        .map(Shortcut::label)
        .chain(startup.iter().map(StartupEntry::label))
        .map(|l| format!("    {l}"))
        .collect();
    let mut prompt = format!(
        "Move and size the \"{title}\" window the way you want it, then click OK.\n\n\
         These will then open it there:\n{}",
        list.join("\n")
    );
    if !kept.is_empty() {
        let list: Vec<String> = kept.iter().map(|(l, why)| format!("    {l}: {why}")).collect();
        prompt.push_str(&format!("\n\nThese will not change:\n{}", list.join("\n")));
    }
    if shortcuts.iter().any(|s| needs_admin(&s.path)) || startup.iter().any(|e| e.key.needs_admin()) {
        prompt.push_str("\n\nSome are shared by all users, so Windows will ask for permission.");
    }
    if !ask_ok_cancel(&prompt) {
        return Ok(None);
    }
    let first = shortcuts.first().map(|s| &s.original).or(startup.first().map(|e| &e.original));
    let hwnd = if unsafe { IsWindow(hwnd) } != 0 {
        hwnd
    } else {
        first.and_then(find_window).ok_or("The window was closed.")?
    };

    let winplace = winplace.display().to_string();
    let mut changes = Changes::default();
    let mut skipped = Vec::new();
    let mut placement = String::new();
    for s in &shortcuts {
        let c = capture(hwnd, &Overrides::default(), Some(&s.original))?;
        if let Some(n) = c.notes.first() {
            skipped.push((s.label(), n.clone()));
            continue;
        }
        placement = c.placement.clone();
        if !s.placed() {
            if let Err(e) = make_backup(&s.path) {
                skipped.push((s.label(), e));
                continue;
            }
        }
        // Keep the shortcut's taskbar ID; add the app's when it had none.
        let aumid = if s.original.aumid.is_none() { c.aumid.clone() } else { None };
        changes.add(
            s.label(),
            needs_admin(&s.path),
            Op::Rewrite {
                file: s.path.clone(),
                target: winplace.clone(),
                args: c.winplace_args.clone(),
                icon: c.icon.clone(),
                aumid,
                description: format!("winplace: opens the window {}", c.placement),
            },
        );
    }
    for e in &startup {
        let c = capture(hwnd, &Overrides::default(), Some(&e.original))?;
        if let Some(n) = c.notes.first() {
            skipped.push((e.label(), n.clone()));
            continue;
        }
        placement = c.placement.clone();
        if !e.placed() {
            if let Err(err) = e.save_backup() {
                skipped.push((e.label(), err));
                continue;
            }
        }
        // Apps start slowly while Windows is starting, and a message about a
        // missing window would be out of place then.
        let args = c.winplace_args.replacen(" -- ", " --timeout 120 --quiet -- ", 1);
        changes.add(
            e.label(),
            e.key.needs_admin(),
            Op::SetRun { key: e.key, name: e.name.clone(), value: format!("{} {args}", quote(&winplace)), expand: false },
        );
    }
    let (done, mut failed) = changes.apply();
    failed.extend(skipped);
    failed.extend(kept);
    forget_old_jump_lists(&shortcuts);

    if done.is_empty() {
        return Err(report("Nothing was changed.", &done, &failed));
    }
    let name = shortcuts.first().map(Shortcut::name).or(startup.first().map(|e| e.name.clone())).unwrap_or(title);
    let head = format!("\"{name}\" now opens {placement}.");
    let mut msg = report(&head, &done, &failed);
    msg.push_str("\n\nTo change it again or undo, click the winplace icon in the notification area.");
    Ok(Some(msg))
}

/// Place from a shortcut (its right-click menu): the shortcut's app's window.
pub fn place_shortcut(lnk: &Path) -> Outcome {
    let lnk = std::path::absolute(lnk).map_err(|e| e.to_string())?;
    let s = Shortcut::load(&lnk).ok_or_else(|| format!("Cannot read the shortcut {}.", lnk.display()))?;
    if s.original.target.is_empty() {
        return Err(format!("Cannot tell which program \"{}\" starts, so winplace cannot launch it.", s.name()));
    }
    let app = App { name: s.name(), shortcuts: vec![s], startup: Vec::new() };
    let hwnd = find_or_open(&app)?;
    place(hwnd, app.shortcuts, Vec::new())
}

/// Change the position of an app that is already placed.
pub fn change(app: App) -> Outcome {
    let hwnd = find_or_open(&app)?;
    place(hwnd, app.shortcuts, app.startup)
}

// ---------------------------------------------------------------- undo

/// Put every shortcut and startup entry of the app back the way it was.
pub fn undo(app: App) -> Outcome {
    let mut changes = Changes::default();
    let mut backups = Vec::new();
    undo_into(&app, &mut changes, &mut backups)?;
    let (done, failed) = finish_undo(changes, backups);
    forget_old_jump_lists(&app.shortcuts);
    if done.is_empty() {
        return Err(report("Nothing was changed.", &done, &failed));
    }
    let head = format!("\"{}\" opens the way it did before winplace.", app.name);
    Ok(Some(report(&head, &done, &failed)))
}

/// Undo every placed app, asking for administrator rights at most once.
/// Returns what was put back, and what was not with the reason.
pub fn undo_all() -> (Vec<String>, Vec<(String, String)>) {
    let apps = placed_apps();
    let mut changes = Changes::default();
    let mut backups = Vec::new();
    let mut failed = Vec::new();
    for app in &apps {
        if let Err(e) = undo_into(app, &mut changes, &mut backups) {
            failed.extend(app.labels().into_iter().map(|l| (l, e.clone())));
        }
        forget_old_jump_lists(&app.shortcuts);
    }
    let (done, more) = finish_undo(changes, backups);
    failed.extend(more);
    (done, failed)
}

fn finish_undo(changes: Changes, backups: Vec<(String, PathBuf)>) -> (Vec<String>, Vec<(String, String)>) {
    let (done, failed) = changes.apply();
    for (label, backup) in backups {
        if done.contains(&label) {
            let _ = std::fs::remove_file(backup);
        }
    }
    (done, failed)
}

/// Point the placed shortcuts and startup entries that use another copy of
/// winplace.exe (an older install) at `winplace`. Returns the folders of the
/// other copies, how many were changed, and what was not with the reason.
pub fn retarget(winplace: &Path) -> (Vec<PathBuf>, usize, Vec<(String, String)>) {
    let ours = winplace.display().to_string();
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut other = |target: &str| {
        let other = !target.eq_ignore_ascii_case(&ours);
        if let Some(d) = Path::new(target).parent().filter(|_| other) {
            if !dirs.iter().any(|x| x.as_os_str().eq_ignore_ascii_case(d.as_os_str())) {
                dirs.push(d.to_path_buf());
            }
        }
        other
    };
    let mut changes = Changes::default();
    for app in placed_apps() {
        for s in app.shortcuts.iter().filter(|s| s.placed() && other(&s.link.target)) {
            changes.add(
                s.label(),
                needs_admin(&s.path),
                Op::Rewrite {
                    file: s.path.clone(),
                    target: ours.clone(),
                    args: s.link.args.clone(),
                    icon: None,
                    aumid: None,
                    description: format!("winplace: opens the window {}", describe(&s.link.args)),
                },
            );
        }
        for e in &app.startup {
            let cur = e.current();
            if other(&cur.target) {
                let value = format!("{} {}", quote(&ours), cur.args);
                changes.add(e.label(), e.key.needs_admin(), Op::SetRun { key: e.key, name: e.name.clone(), value, expand: false });
            }
        }
    }
    let (done, failed) = changes.apply();
    (dirs, done.len(), failed)
}

fn undo_into(app: &App, changes: &mut Changes, backups: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    for s in app.shortcuts.iter().filter(|s| s.placed()) {
        let backup = backup_path(&s.path)?;
        if shell::read_link(&backup).is_some_and(|l| !is_winplace(&l.target)) {
            changes.add(s.label(), needs_admin(&s.path), Op::Copy { from: backup.clone(), to: s.path.clone() });
            backups.push((s.label(), backup));
        } else {
            changes.add(
                s.label(),
                needs_admin(&s.path),
                Op::Rewrite {
                    file: s.path.clone(),
                    target: s.original.target.clone(),
                    args: s.original.args.clone(),
                    icon: None,
                    aumid: None,
                    description: String::new(),
                },
            );
        }
    }
    for e in app.startup.iter().filter(|e| e.placed()) {
        let (value, expand) = e.original_value();
        changes.add(e.label(), e.key.needs_admin(), Op::SetRun { key: e.key, name: e.name.clone(), value, expand });
        backups.push((e.label(), e.backup_path()?));
    }
    Ok(())
}

/// Undo from a shortcut (its right-click menu): the shortcut's whole app.
pub fn undo_shortcut(lnk: &Path) -> Outcome {
    let lnk = std::path::absolute(lnk).map_err(|e| e.to_string())?;
    let s = Shortcut::load(&lnk).ok_or_else(|| format!("Cannot read the shortcut {}.", lnk.display()))?;
    if !s.placed() {
        return Err(format!("\"{}\" is not placed by winplace, so there is nothing to undo.", s.name()));
    }
    let same = |p: &Path| p.as_os_str().eq_ignore_ascii_case(lnk.as_os_str());
    let app = placed_apps()
        .into_iter()
        .find(|a| a.shortcuts.iter().any(|x| same(&x.path)))
        .unwrap_or_else(|| App { name: s.name(), shortcuts: vec![s.clone()], startup: Vec::new() });
    undo(app)
}

// ---------------------------------------------------------------- changing files

fn make_backup(file: &Path) -> Result<(), String> {
    let backup = backup_path(file)?;
    if let Some(dir) = backup.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::copy(file, &backup).map(|_| ()).map_err(|e| format!("cannot back it up: {e}"))
}

/// One change to a shortcut file or startup entry. Changes to those shared by
/// all users are done together, by one copy of this program run as administrator.
pub enum Op {
    Rewrite {
        file: PathBuf,
        target: String,
        args: String,
        icon: Option<(String, i32)>,
        aumid: Option<String>,
        description: String,
    },
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    SetRun {
        key: RunKey,
        name: String,
        value: String,
        expand: bool,
    },
}

impl Op {
    fn run(&self) -> Result<(), String> {
        match self {
            Op::Rewrite { file, target, args, icon, aumid, description } => shell::rewrite_link(
                file,
                target,
                args,
                icon.as_ref().map(|(p, i)| (p.as_str(), *i)),
                aumid.as_deref(),
                Some(description),
            )
            .map_err(|e| e.message().to_string()),
            Op::Copy { from, to } => std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string()),
            Op::SetRun { key, name, value, expand } => startup::set(*key, name, value, *expand),
        }
    }

    fn to_args(&self, out: &mut Vec<String>) {
        match self {
            Op::Rewrite { file, target, args, icon, aumid, description } => {
                let (ip, ii) = icon.clone().unwrap_or_default();
                out.extend([
                    "rewrite".into(),
                    file.display().to_string(),
                    target.clone(),
                    args.clone(),
                    ip,
                    ii.to_string(),
                    aumid.clone().unwrap_or_default(),
                    description.clone(),
                ]);
            }
            Op::Copy { from, to } => {
                out.extend(["copy".into(), from.display().to_string(), to.display().to_string()])
            }
            Op::SetRun { key, name, value, expand } => out.extend([
                "setrun".into(),
                key.id().into(),
                name.clone(),
                value.clone(),
                if *expand { "expand" } else { "sz" }.into(),
            ]),
        }
    }
}

/// Run the changes given on the command line (by `Changes::apply`), as
/// administrator. Returns which failed: bit i for change i (the last bit
/// stands for every change past it), or every bit if the arguments are bad.
pub fn run_admin_ops(args: &[&str]) -> u32 {
    let mut rest = args;
    let mut failed = 0u32;
    for i in 0.. {
        let op = match rest {
            [] => return failed,
            ["rewrite", file, target, args, ip, ii, aumid, desc, tail @ ..] => {
                rest = tail;
                Op::Rewrite {
                    file: file.into(),
                    target: target.to_string(),
                    args: args.to_string(),
                    icon: (!ip.is_empty()).then(|| (ip.to_string(), ii.parse().unwrap_or(0))),
                    aumid: (!aumid.is_empty()).then(|| aumid.to_string()),
                    description: desc.to_string(),
                }
            }
            ["copy", from, to, tail @ ..] => {
                rest = tail;
                Op::Copy { from: from.into(), to: to.into() }
            }
            ["setrun", key, name, value, kind, tail @ ..] => {
                rest = tail;
                let Some(key) = RunKey::from_id(key) else { return u32::MAX };
                Op::SetRun { key, name: name.to_string(), value: value.to_string(), expand: *kind == "expand" }
            }
            _ => return u32::MAX,
        };
        if op.run().is_err() {
            failed |= 1 << i.min(31);
        }
    }
    unreachable!()
}

#[derive(Default)]
struct Changes {
    direct: Vec<(String, Op)>,
    admin: Vec<(String, Op)>,
}

impl Changes {
    fn add(&mut self, label: String, admin: bool, op: Op) {
        if admin { self.admin.push((label, op)) } else { self.direct.push((label, op)) }
    }

    /// Returns the labels changed, and those not changed with the reason.
    fn apply(self) -> (Vec<String>, Vec<(String, String)>) {
        let (mut done, mut failed) = (Vec::new(), Vec::new());
        for (label, op) in self.direct {
            match op.run() {
                Ok(()) => done.push(label),
                Err(e) => failed.push((label, e)),
            }
        }
        if !self.admin.is_empty() {
            let mut args = vec!["--elevated".to_string()];
            for (_, op) in &self.admin {
                op.to_args(&mut args);
            }
            match run_elevated(&args) {
                Ok(mask) => {
                    for (i, (label, _)) in self.admin.into_iter().enumerate() {
                        if mask & (1 << i.min(31)) == 0 {
                            done.push(label);
                        } else {
                            failed.push((label, "could not be changed, even as administrator".into()));
                        }
                    }
                }
                Err(e) => failed.extend(self.admin.into_iter().map(|(l, _)| (l, e.clone()))),
            }
        }
        (done, failed)
    }
}

fn report(head: &str, done: &[String], failed: &[(String, String)]) -> String {
    let mut msg = head.to_string();
    if !done.is_empty() {
        msg.push_str("\n\nChanged:");
        for l in done {
            msg.push_str(&format!("\n    {l}"));
        }
    }
    if !failed.is_empty() {
        msg.push_str("\n\nNot changed:");
        for (l, e) in failed {
            msg.push_str(&format!("\n    {l}: {e}"));
        }
    }
    msg
}

/// Earlier versions added items to the taskbar button's jump list; remove them.
fn forget_old_jump_lists(shortcuts: &[Shortcut]) {
    for id in shortcuts.iter().filter_map(|s| s.original.aumid.as_deref()) {
        if shell::jump_list_owner(id) == shell::JumpListOwner::Us {
            shell::delete_jump_list(id);
        }
    }
}

/// Remove the jump lists earlier versions added to pinned apps.
pub fn forget_all_old_jump_lists() {
    let pins: Vec<Shortcut> = shell::pinned_links().iter().filter_map(|p| Shortcut::load(p)).collect();
    forget_old_jump_lists(&pins);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What placing each placed app's open window would change, without
    /// changing anything: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn what_place_would_change() {
        shell::com_init();
        for a in placed_apps() {
            let original = a.main_shortcut().map(|s| s.original.clone()).unwrap_or_else(|| a.startup[0].original.clone());
            let Some(h) = find_window(&original) else {
                println!("{}: no window open", a.name);
                continue;
            };
            let shortcuts = shortcuts_for_window(h);
            println!("{} ({})", a.name, window_title(h));
            println!("  exe {:?}", process_exe_path(window_pid(h)));
            for s in &shortcuts {
                println!("    {} [{} | {}]", s.label(), s.original.target, s.original.args);
            }
            for e in startup_for_window(h, &shortcuts) {
                println!("    {} [hidden: {}]", e.label(), e.starts_hidden());
            }
        }
    }

    /// Lists this machine's placed apps: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn list_placed_apps() {
        shell::com_init();
        let t = Instant::now();
        placed_apps();
        println!("first scan took {:?}", t.elapsed());
        let t = Instant::now();
        let apps = placed_apps();
        println!("second scan took {:?}", t.elapsed());
        for a in apps {
            println!("{}: opens {}", a.name, a.placement());
            for s in &a.shortcuts {
                println!("    {}", s.label());
            }
        }
    }

    #[test]
    fn describes_placements() {
        assert_eq!(
            describe(r#"--x 217 --y 160 --width 686 --height 513 -- C:\a.exe --maximize"#),
            "686 x 513 at 217, 160"
        );
        assert_eq!(
            describe(r#"--x 2560 --y -255 --maximize --exe Discord.exe -- "C:\x y\Discord.exe""#),
            "maximized on the monitor at 2560, -255"
        );
    }
}
