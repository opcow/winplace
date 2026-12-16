//! Shell shortcuts (.lnk) and AppUserModelIDs, through COM.
//!
//! The AppUserModelID is what the taskbar groups buttons by. A pinned shortcut
//! with the same ID as an app's windows shares one taskbar button with them.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_Title};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, KDC_RECENT,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::{PropVariantToStringAlloc, PROPVARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// What we need to know about an existing shortcut.
#[derive(Clone, Default)]
pub struct LinkInfo {
    pub target: String,
    pub args: String,
    pub icon: Option<(String, i32)>,
    pub aumid: Option<String>,
}

pub struct NewLink<'a> {
    pub target: &'a str,
    pub args: &'a str,
    pub workdir: Option<&'a str>,
    pub icon: Option<(&'a str, i32)>,
    pub aumid: Option<&'a str>,
    pub description: &'a str,
}

fn read_string_prop(store: &IPropertyStore) -> Option<String> {
    unsafe {
        let pv = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let p = PropVariantToStringAlloc(&pv).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

/// The ID set on the window itself, if the app set one there.
pub fn window_aumid(hwnd: isize) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(HWND(hwnd as *mut _)).ok()?;
        read_string_prop(&store)
    }
}

/// The ID of a packaged (Microsoft Store / MSIX) app's process.
pub fn package_aumid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut len = 0u32;
        let _ = GetApplicationUserModelId(h, &mut len, None);
        let mut result = None;
        if len > 0 {
            let mut buf = vec![0u16; len as usize];
            if GetApplicationUserModelId(h, &mut len, Some(PWSTR(buf.as_mut_ptr()))).0 == 0 {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                result = Some(String::from_utf16_lossy(&buf[..end]));
            }
        }
        let _ = CloseHandle(h);
        result.filter(|s| !s.is_empty())
    }
}

fn utf16(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn read_link(file: &Path) -> Option<LinkInfo> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let name = HSTRING::from(file.as_os_str());
        link.cast::<IPersistFile>().ok()?.Load(PCWSTR(name.as_ptr()), STGM_READ).ok()?;

        let mut buf = vec![0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let target = utf16(&buf);

        let mut abuf = vec![0u16; 4096];
        let args = link.GetArguments(&mut abuf).map(|_| utf16(&abuf)).unwrap_or_default();

        let mut ibuf = vec![0u16; 1024];
        let mut idx = 0i32;
        let icon = link
            .GetIconLocation(&mut ibuf, &mut idx)
            .ok()
            .map(|_| utf16(&ibuf))
            .filter(|s| !s.is_empty())
            .map(|s| (expand_env(&s), idx));

        let aumid = link.cast::<IPropertyStore>().ok().and_then(|s| read_string_prop(&s));
        Some(LinkInfo { target, args, icon, aumid })
    }
}

pub fn write_link(file: &Path, l: &NewLink) -> windows::core::Result<()> {
    let w = |s: &str| HSTRING::from(s);
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let target = w(l.target);
        link.SetPath(PCWSTR(target.as_ptr()))?;
        let args = w(l.args);
        link.SetArguments(PCWSTR(args.as_ptr()))?;
        let desc = w(l.description);
        link.SetDescription(PCWSTR(desc.as_ptr()))?;
        if let Some(d) = l.workdir {
            let d = w(d);
            link.SetWorkingDirectory(PCWSTR(d.as_ptr()))?;
        }
        if let Some((path, idx)) = l.icon {
            let p = w(path);
            link.SetIconLocation(PCWSTR(p.as_ptr()), idx)?;
        }
        if let Some(id) = l.aumid {
            set_aumid(&link, id)?;
        }
        let name = HSTRING::from(file.as_os_str());
        link.cast::<IPersistFile>()?.Save(PCWSTR(name.as_ptr()), true)?;
    }
    Ok(())
}

unsafe fn set_aumid(link: &IShellLinkW, id: &str) -> windows::core::Result<()> {
    unsafe { set_string_prop(link, &PKEY_AppUserModel_ID, id) }
}

unsafe fn set_string_prop(link: &IShellLinkW, key: &PROPERTYKEY, value: &str) -> windows::core::Result<()> {
    let value = HSTRING::from(value);
    let store: IPropertyStore = link.cast()?;
    // Borrow the HSTRING's buffer; the property store copies it.
    // PROPVARIANT's Drop would PropVariantClear (free) that borrowed
    // buffer, so it must never run here.
    unsafe {
        let mut pv = std::mem::ManuallyDrop::new(PROPVARIANT::default());
        (*pv.Anonymous.Anonymous).vt = VT_LPWSTR;
        (*pv.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(value.as_ptr() as *mut u16);
        store.SetValue(key, &*pv)?;
        store.Commit()
    }
}

/// One entry in the Tasks section of a jump list (the taskbar's right-click menu).
pub struct Task<'a> {
    pub title: &'a str,
    pub program: &'a str,
    pub args: &'a str,
    pub icon: Option<(&'a str, i32)>,
}

/// Replace the jump list of every taskbar button with this taskbar ID.
pub fn set_jump_list(aumid: &str, tasks: &[Task]) -> windows::core::Result<()> {
    unsafe {
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let id = HSTRING::from(aumid);
        list.SetAppID(PCWSTR(id.as_ptr()))?;
        let mut min_slots = 0u32;
        let _removed: IObjectArray = list.BeginList(&mut min_slots)?;
        let items: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for t in tasks {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let p = HSTRING::from(t.program);
            link.SetPath(PCWSTR(p.as_ptr()))?;
            let a = HSTRING::from(t.args);
            link.SetArguments(PCWSTR(a.as_ptr()))?;
            if let Some((path, idx)) = t.icon {
                let ip = HSTRING::from(path);
                link.SetIconLocation(PCWSTR(ip.as_ptr()), idx)?;
            }
            set_string_prop(&link, &PKEY_Title, t.title)?;
            items.AddObject(&link)?;
        }
        list.AddUserTasks(&items.cast::<IObjectArray>()?)?;
        // An app without a list of its own shows recent files; keep them.
        let _ = list.AppendKnownCategory(KDC_RECENT);
        list.CommitList()
    }
}

pub fn delete_jump_list(aumid: &str) {
    unsafe {
        if let Ok(list) =
            CoCreateInstance::<_, ICustomDestinationList>(&DestinationList, None, CLSCTX_INPROC_SERVER)
        {
            let id = HSTRING::from(aumid);
            let _ = list.DeleteList(PCWSTR(id.as_ptr()));
        }
    }
}

/// Who wrote the jump list for this taskbar ID.
#[derive(PartialEq)]
pub enum JumpListOwner {
    None,
    Us,
    App,
}

/// Windows keeps each custom jump list in a file named after a CRC-64 of the
/// upper-case taskbar ID. A list we wrote names winplace-menu.exe in its tasks.
pub fn jump_list_owner(aumid: &str) -> JumpListOwner {
    let Some(appdata) = std::env::var_os("APPDATA") else { return JumpListOwner::None };
    let mut crc = u64::MAX;
    for b in aumid.to_uppercase().encode_utf16().flat_map(u16::to_le_bytes) {
        crc ^= b as u64;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x92C6_4265_D321_39A4 } else { crc >> 1 };
        }
    }
    let file = PathBuf::from(appdata)
        .join(r"Microsoft\Windows\Recent\CustomDestinations")
        .join(format!("{crc:x}.customDestinations-ms"));
    let Ok(bytes) = std::fs::read(file) else { return JumpListOwner::None };
    // The path is UTF-16 but not always at an even offset: match bytes anywhere.
    let needle: Vec<u8> = "winplace-menu.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let ours = bytes.windows(needle.len()).any(|w| {
        w.iter().zip(&needle).all(|(a, b)| a.to_ascii_lowercase() == *b)
    });
    if ours {
        JumpListOwner::Us
    } else if bytes.len() > 24 {
        // An empty list is a 12- or 24-byte header.
        JumpListOwner::App
    } else {
        JumpListOwner::None
    }
}

/// Shortcuts pinned to the taskbar.
pub fn pinned_links() -> Vec<PathBuf> {
    let Some(a) = std::env::var_os("APPDATA") else { return Vec::new() };
    let dir = PathBuf::from(a).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
                .collect()
        })
        .unwrap_or_default()
}

/// Change an existing shortcut's target and arguments, keeping everything
/// else (name, working folder, hotkey). The icon, taskbar ID and description
/// (the tooltip) are set only when given.
pub fn rewrite_link(
    file: &Path,
    target: &str,
    args: &str,
    icon: Option<(&str, i32)>,
    aumid: Option<&str>,
    description: Option<&str>,
) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let name = HSTRING::from(file.as_os_str());
        let pf = link.cast::<IPersistFile>()?;
        pf.Load(PCWSTR(name.as_ptr()), STGM_READ)?;
        let t = HSTRING::from(target);
        link.SetPath(PCWSTR(t.as_ptr()))?;
        let a = HSTRING::from(args);
        link.SetArguments(PCWSTR(a.as_ptr()))?;
        if let Some((path, idx)) = icon {
            let p = HSTRING::from(path);
            link.SetIconLocation(PCWSTR(p.as_ptr()), idx)?;
        }
        if let Some(id) = aumid {
            set_aumid(&link, id)?;
        }
        if let Some(d) = description {
            let d = HSTRING::from(d);
            link.SetDescription(PCWSTR(d.as_ptr()))?;
        }
        pf.Save(PCWSTR(name.as_ptr()), true)?;
    }
    Ok(())
}

/// All .lnk files in the per-user and all-users Start menus.
pub fn start_menu_links() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(a) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(p) = std::env::var_os("ProgramData") {
        roots.push(PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let mut out = Vec::new();
    while let Some(dir) = roots.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                roots.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                out.push(p);
            }
        }
    }
    out
}

/// The user's Desktop folder, wherever it is redirected (e.g. OneDrive).
pub fn desktop() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Another Start menu shortcut that already uses this taskbar ID. The Start
/// menu lists one entry per ID, so a second shortcut with it stays hidden.
pub fn start_menu_link_with_aumid(aumid: &str, except: &Path) -> Option<PathBuf> {
    start_menu_links().into_iter().find(|p| {
        !p.eq(except)
            && read_link(p)
                .and_then(|l| l.aumid)
                .is_some_and(|id| id.eq_ignore_ascii_case(aumid))
    })
}

pub fn user_start_menu() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs"))
}

/// Expand %VAR% references, as shortcut icon paths often contain them.
fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

