//! Small helpers: message boxes, command lines, the registry, elevation.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDOK, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OKCANCEL, MB_SETFOREGROUND,
    MB_TOPMOST, MB_YESNO, MessageBoxW, SW_HIDE, SW_SHOWNORMAL,
};

/// Ok(Some(text)) shows text; Err("") means the error was already shown.
pub type Outcome = Result<Option<String>, String>;

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

pub fn message_box(text: &str, flags: u32) -> i32 {
    let t = wide(text);
    let c = wide("winplace");
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), flags | MB_TOPMOST | MB_SETFOREGROUND)
    }
}

pub fn ask_ok_cancel(text: &str) -> bool {
    message_box(text, MB_OKCANCEL | MB_ICONINFORMATION) == IDOK
}

pub fn ask_yes_no(text: &str) -> bool {
    message_box(text, MB_YESNO | MB_ICONQUESTION) == IDYES
}

/// Show an outcome; returns the process exit code for it.
pub fn show(outcome: Outcome) -> i32 {
    match outcome {
        Ok(Some(msg)) => {
            message_box(&msg, MB_ICONINFORMATION);
            0
        }
        Ok(None) => 0,
        Err(e) => {
            if !e.is_empty() {
                message_box(&e, MB_ICONERROR);
            }
            1
        }
    }
}

// ---------------------------------------------------------------- registry (HKCU)

pub fn reg_set(key: &str, name: &str, value: &str) -> Result<(), String> {
    let v = wide(value);
    reg_write(key, name, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32)
}

pub fn reg_set_dword(key: &str, name: &str, value: u32) -> Result<(), String> {
    reg_write(key, name, REG_DWORD, &value as *const u32 as *const u8, 4)
}

fn reg_write(key: &str, name: &str, kind: u32, data: *const u8, len: u32) -> Result<(), String> {
    let k = wide(key);
    let n = wide(name);
    unsafe {
        let mut h: HKEY = std::ptr::null_mut();
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut h,
            std::ptr::null_mut(),
        );
        if r != 0 {
            return Err(format!("Cannot create HKCU\\{key} (error {r})"));
        }
        let r = RegSetValueExW(
            h,
            if name.is_empty() { std::ptr::null() } else { n.as_ptr() },
            0,
            kind,
            data,
            len,
        );
        RegCloseKey(h);
        if r != 0 {
            return Err(format!("Cannot write HKCU\\{key} (error {r})"));
        }
    }
    Ok(())
}

pub fn reg_get(key: &str, name: &str) -> Option<String> {
    let k = wide(key);
    let n = wide(name);
    let name_ptr = if name.is_empty() { std::ptr::null() } else { n.as_ptr() };
    unsafe {
        let mut size = 0u32;
        let get = |data: *mut u16, size: &mut u32| {
            RegGetValueW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                name_ptr,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                data as *mut _,
                size,
            )
        };
        if get(std::ptr::null_mut(), &mut size) != 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        if get(buf.as_mut_ptr(), &mut size) != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn reg_delete_value(key: &str, name: &str) {
    let k = wide(key);
    let n = wide(name);
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
}

pub fn reg_delete_tree(key: &str) {
    let k = wide(key);
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
}

// ---------------------------------------------------------------- processes

/// Open a file (a shortcut starts its program), or run a program with arguments.
pub fn shell_open(file: &Path, args: Option<&str>) -> Result<(), String> {
    let f = wide(file.as_os_str());
    let verb = wide("open");
    let a = args.map(wide);
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            f.as_ptr(),
            a.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if r as isize > 32 { Ok(()) } else { Err(format!("Could not open {}.", file.display())) }
}

/// Run this program again as administrator and wait for it.
/// Returns the elevated run's exit code: which of its changes failed.
pub fn run_elevated(args: &[String]) -> Result<u32, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = wide(exe.as_os_str());
    let params: Vec<String> = args.iter().map(|a| quote_arg(a)).collect();
    let params = wide(params.join(" "));
    let verb = wide("runas");
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = file.as_ptr();
        sei.lpParameters = params.as_ptr();
        sei.nShow = SW_HIDE;
        if ShellExecuteExW(&mut sei) == 0 {
            return Err(if GetLastError() == ERROR_CANCELLED {
                "shared by all users, and Windows did not get permission to change it".into()
            } else {
                format!("could not get administrator rights: {}", std::io::Error::last_os_error())
            });
        }
        WaitForSingleObject(sei.hProcess, INFINITE);
        let mut code = u32::MAX;
        GetExitCodeProcess(sei.hProcess, &mut code);
        CloseHandle(sei.hProcess);
        Ok(code)
    }
}

/// Some shortcuts that come with Windows are kept open by the system, so
/// nobody can change them (not even an administrator).
pub fn locked(p: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    let busy = || {
        matches!(
            std::fs::OpenOptions::new().read(true).share_mode(0).open(p),
            Err(e) if e.raw_os_error() == Some(32) // ERROR_SHARING_VIOLATION
        )
    };
    // Explorer may be reading it for a moment: only a lasting lock counts.
    busy() && {
        std::thread::sleep(std::time::Duration::from_millis(250));
        busy()
    }
}

/// Shortcuts in the all-users Start menu can only be changed by an administrator.
pub fn needs_admin(p: &Path) -> bool {
    matches!(
        std::fs::OpenOptions::new().write(true).open(p),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied
    )
}

/// Where the original of a converted shortcut is kept.
pub fn backup_path(lnk: &Path) -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set.")?;
    let key: String = lnk
        .display()
        .to_string()
        .to_lowercase()
        .chars()
        .map(|c| if matches!(c, '\\' | '/' | ':') { '_' } else { c })
        .collect();
    Ok(PathBuf::from(base).join(r"winplace\backups").join(key))
}

// ---------------------------------------------------------------- command lines

/// Quote one argument so the C runtime's command-line parsing gives it back unchanged.
pub fn quote_arg(s: &str) -> String {
    if !s.is_empty() && !s.contains([' ', '\t', '"']) {
        return s.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in s.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

/// Split a command line into arguments, as the C runtime does.
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut started, mut slashes) = (false, false, 0);
    for c in s.chars() {
        if c == '\\' {
            slashes += 1;
            started = true;
            continue;
        }
        if c == '"' {
            cur.push_str(&"\\".repeat(slashes / 2));
            if slashes % 2 == 1 {
                cur.push('"');
            } else {
                quoted = !quoted;
            }
            slashes = 0;
            started = true;
            continue;
        }
        cur.push_str(&"\\".repeat(slashes));
        slashes = 0;
        if c.is_whitespace() && !quoted {
            if started {
                out.push(std::mem::take(&mut cur));
                started = false;
            }
        } else {
            cur.push(c);
            started = true;
        }
    }
    cur.push_str(&"\\".repeat(slashes));
    if started {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_and_split_round_trip() {
        let args = [
            "--x",
            "-5",
            r"C:\Program Files\App\app.exe",
            r#"say "hi""#,
            r"ends with slash\",
            r"C:\dir\",
            "",
            r"a\\b",
        ];
        let line: Vec<String> = args.iter().map(|a| quote_arg(a)).collect();
        assert_eq!(split_args(&line.join(" ")), args);
    }

    #[test]
    fn splits_winplace_command() {
        let w = split_args(
            r#"--x 0 --y 0 --width 800 --height 600 --exe Discord.exe -- "C:\Users\me\AppData\Local\Discord\Update.exe" --processStart Discord.exe"#,
        );
        let i = w.iter().position(|s| s == "--").unwrap();
        assert_eq!(w[i + 1], r"C:\Users\me\AppData\Local\Discord\Update.exe");
        assert_eq!(w[i + 2..], ["--processStart", "Discord.exe"]);
    }
}
