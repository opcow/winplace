//! Programs started with Windows by the registry's Run keys. A placed app's
//! entry is pointed at winplace like its shortcuts are; the original command
//! is kept in %LOCALAPPDATA%\winplace\backups.

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_EXPAND_SZ,
    REG_SZ, RegCloseKey, RegEnumValueW, RegOpenKeyExW, RegSetValueExW,
};

use crate::apps::original_link;
use crate::capture::is_winplace;
use crate::shell::LinkInfo;
use crate::util::*;

/// The Run keys winplace looks at.
#[derive(Clone, Copy, PartialEq)]
pub enum RunKey {
    User,
    Machine,
    /// 32-bit programs' entries for all users.
    Machine32,
}

impl RunKey {
    const ALL: [RunKey; 3] = [RunKey::User, RunKey::Machine, RunKey::Machine32];

    fn root(self) -> HKEY {
        if self == RunKey::User { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE }
    }

    fn path(self) -> &'static str {
        match self {
            RunKey::Machine32 => r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            _ => r"Software\Microsoft\Windows\CurrentVersion\Run",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            RunKey::User => "hkcu",
            RunKey::Machine => "hklm",
            RunKey::Machine32 => "hklm32",
        }
    }

    pub fn from_id(id: &str) -> Option<RunKey> {
        RunKey::ALL.into_iter().find(|k| k.id() == id)
    }

    /// Entries for all users can only be changed by an administrator.
    pub fn needs_admin(self) -> bool {
        self != RunKey::User
    }
}

/// One Run entry, and what it started before winplace (the same, if unchanged).
#[derive(Clone)]
pub struct StartupEntry {
    pub key: RunKey,
    pub name: String,
    pub command: String,
    expand: bool,
    pub original: LinkInfo,
}

impl StartupEntry {
    fn new(key: RunKey, name: String, command: String, expand: bool) -> StartupEntry {
        let mut e = StartupEntry { key, name, command, expand, original: LinkInfo::default() };
        let current = parse(&e.command, e.expand);
        e.original = if is_winplace(&current.target) {
            match e.read_backup() {
                Some((cmd, expand)) => parse(&cmd, expand),
                None => original_link(&current, Path::new("")).unwrap_or(current),
            }
        } else {
            current
        };
        e
    }

    pub fn placed(&self) -> bool {
        is_winplace(&self.current().target)
    }

    /// What it starts now.
    pub fn current(&self) -> LinkInfo {
        parse(&self.command, self.expand)
    }

    /// "Starts with Windows: Discord".
    pub fn label(&self) -> String {
        let all = match self.key {
            RunKey::User => "",
            RunKey::Machine => " (all users)",
            RunKey::Machine32 => " (all users, 32-bit)",
        };
        format!("Starts with Windows: {}{all}", self.name)
    }

    /// Start it now, as Windows would.
    pub fn run(&self) -> Result<(), String> {
        let l = parse(&self.command, self.expand);
        shell_open(Path::new(&l.target), (!l.args.is_empty()).then_some(l.args.as_str()))
    }

    /// Does it start the app without a window (in the tray, minimized)?
    /// Then there is nothing to place, and winplace would wait in vain.
    pub fn starts_hidden(&self) -> bool {
        let a = self.original.args.to_lowercase();
        ["minimi", "silent", "hidden", "background", "tray", "/min", "-min"].iter().any(|w| a.contains(w))
    }

    pub fn same(&self, other: &StartupEntry) -> bool {
        self.key == other.key && self.name.eq_ignore_ascii_case(&other.name)
    }

    pub fn backup_path(&self) -> Result<PathBuf, String> {
        let key: String = format!("run_{}_{}.txt", self.key.id(), self.name.to_lowercase())
            .chars()
            .map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
            .collect();
        let lnk_backup = backup_path(Path::new("x"))?;
        Ok(lnk_backup.with_file_name(key))
    }

    /// Keep the command as it is now, to put back on undo.
    pub fn save_backup(&self) -> Result<(), String> {
        let path = self.backup_path()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let kind = if self.expand { "expand" } else { "sz" };
        std::fs::write(&path, format!("{kind}\n{}", self.command)).map_err(|e| format!("cannot back it up: {e}"))
    }

    fn read_backup(&self) -> Option<(String, bool)> {
        let text = std::fs::read_to_string(self.backup_path().ok()?).ok()?;
        let (kind, cmd) = text.split_once('\n')?;
        (!is_winplace(&parse(cmd, false).target)).then(|| (cmd.to_string(), kind == "expand"))
    }

    /// The command to put back on undo, and whether it is REG_EXPAND_SZ.
    pub fn original_value(&self) -> (String, bool) {
        self.read_backup().unwrap_or_else(|| {
            let o = &self.original;
            let cmd = if o.args.is_empty() { quote_arg(&o.target) } else { format!("{} {}", quote_arg(&o.target), o.args) };
            (cmd, false)
        })
    }
}

/// Every Run entry, for this user and for all users.
pub fn all() -> Vec<StartupEntry> {
    let mut out = Vec::new();
    for key in RunKey::ALL {
        let path = wide(key.path());
        let mut hk: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(key.root(), path.as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut hk) != ERROR_SUCCESS {
                continue;
            }
            let mut name = vec![0u16; 16384];
            let mut data = vec![0u16; 32768];
            for i in 0.. {
                let mut nlen = name.len() as u32;
                let mut dlen = (data.len() * 2) as u32;
                let mut ty = 0u32;
                let r = RegEnumValueW(
                    hk,
                    i,
                    name.as_mut_ptr(),
                    &mut nlen,
                    std::ptr::null(),
                    &mut ty,
                    data.as_mut_ptr() as *mut u8,
                    &mut dlen,
                );
                if r != ERROR_SUCCESS {
                    break;
                }
                if ty != REG_SZ && ty != REG_EXPAND_SZ {
                    continue;
                }
                let n = String::from_utf16_lossy(&name[..nlen as usize]);
                let d = &data[..(dlen as usize / 2)];
                let d = String::from_utf16_lossy(d.split(|&c| c == 0).next().unwrap_or(&[]));
                if !d.trim().is_empty() {
                    out.push(StartupEntry::new(key, n, d, ty == REG_EXPAND_SZ));
                }
            }
            RegCloseKey(hk);
        }
    }
    out
}

/// Set a Run entry's command.
pub fn set(key: RunKey, name: &str, value: &str, expand: bool) -> Result<(), String> {
    let path = wide(key.path());
    let n = wide(name);
    let v = wide(value);
    let mut hk: HKEY = std::ptr::null_mut();
    unsafe {
        let r = RegOpenKeyExW(key.root(), path.as_ptr(), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, &mut hk);
        if r != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(r as i32).to_string());
        }
        let ty = if expand { REG_EXPAND_SZ } else { REG_SZ };
        let r = RegSetValueExW(hk, n.as_ptr(), 0, ty, v.as_ptr() as *const u8, (v.len() * 2) as u32);
        RegCloseKey(hk);
        if r != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(r as i32).to_string());
        }
    }
    Ok(())
}

/// A Run command as a program and its arguments. The program's path may be
/// unquoted even with spaces in it, as Windows allows.
fn parse(command: &str, expand: bool) -> LinkInfo {
    let command = if expand { expand_vars(command) } else { command.to_string() };
    let words = split_args(&command);
    let mut n = 1;
    if !command.trim_start().starts_with('"') {
        // "C:\Program Files\App\app.exe -min": find where the path ends.
        for k in 1..=words.len() {
            let candidate = words[..k].join(" ");
            if Path::new(&candidate).is_file() {
                n = k;
                break;
            }
        }
    }
    let target = words.get(..n.min(words.len())).map(|w| w.join(" ")).unwrap_or_default();
    let args: Vec<String> = words.iter().skip(n).map(|w| quote_arg(w)).collect();
    LinkInfo { target, args: args.join(" "), icon: None, aumid: None }
}

/// Replace %NAME% with the environment variable's value.
fn expand_vars(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                match std::env::var(name) {
                    Ok(v) if !name.is_empty() => out.push_str(&v),
                    _ => out.push_str(&rest[i..i + j + 2]),
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_run_commands() {
        let l = parse(r#""C:\Users\me\AppData\Local\Discord\Update.exe" --processStart Discord.exe"#, false);
        assert_eq!(l.target, r"C:\Users\me\AppData\Local\Discord\Update.exe");
        assert_eq!(l.args, "--processStart Discord.exe");
        let sys = std::env::var("SystemRoot").unwrap();
        let l = parse(r"%SystemRoot%\System32\cmd.exe /c x", true);
        assert_eq!(l.target, format!(r"{sys}\System32\cmd.exe"));
        assert_eq!(l.args, "/c x");
        assert_eq!(expand_vars("a%NO_SUCH_VAR_X%b%"), "a%NO_SUCH_VAR_X%b%");
    }

    /// Lists this machine's Run entries: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn list_entries() {
        for e in all() {
            println!("{} | {} | {} {}", e.label(), e.command, e.original.target, e.original.args);
        }
    }
}
