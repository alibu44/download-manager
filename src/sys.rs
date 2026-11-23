//! Small desktop integrations: opening files, start with Windows, magnet / .torrent handler, the Windows colour theme.

#[cfg(windows)]
mod win {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_NAME: &str = "DownloadManager";

    fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

    /// ShellExecute, unlike `explorer <path>`, copes with commas and other odd characters in names.
    pub fn shell(verb: &str, file: &str, params: Option<&str>) -> bool {
        let (verb, file) = (w(verb), w(file));
        let params = params.map(w);
        let r = unsafe {
            ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ref().map_or(null(), |p| p.as_ptr()), null(), SW_SHOWNORMAL)
        };
        r as isize > 32
    }

    fn read_dword(key: &str, name: &str) -> Option<u32> {
        let mut v: u32 = 0;
        let mut n = 4u32;
        let ok = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, w(key).as_ptr(), w(name).as_ptr(), RRF_RT_REG_DWORD, null_mut(), (&mut v as *mut u32).cast(), &mut n)
        } == 0;
        ok.then_some(v)
    }

    pub fn autostart_command() -> Option<String> {
        let mut buf = vec![0u16; 2048];
        let mut n = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, w(RUN_KEY).as_ptr(), w(RUN_NAME).as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut n)
        } == 0;
        ok.then(|| String::from_utf16_lossy(&buf[..(n as usize / 2).saturating_sub(1)]))
    }

    pub fn set_autostart(on: bool) {
        unsafe {
            if on {
                let Ok(exe) = std::env::current_exe() else { return };
                let cmd = w(&format!("\"{}\" --minimized", exe.display()));
                RegSetKeyValueW(HKEY_CURRENT_USER, w(RUN_KEY).as_ptr(), w(RUN_NAME).as_ptr(), REG_SZ, cmd.as_ptr().cast(), (cmd.len() * 2) as u32);
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, w(RUN_KEY).as_ptr(), w(RUN_NAME).as_ptr());
            }
        }
    }

    fn read_sz(root: HKEY, key: &str, name: Option<&str>) -> Option<String> {
        let mut buf = vec![0u16; 4096];
        let mut n = (buf.len() * 2) as u32;
        let name = name.map(w);
        let ok = unsafe {
            RegGetValueW(root, w(key).as_ptr(), name.as_ref().map_or(null(), |v| v.as_ptr()), RRF_RT_REG_SZ, null_mut(),
                         buf.as_mut_ptr().cast(), &mut n)
        } == 0;
        ok.then(|| String::from_utf16_lossy(&buf[..(n as usize / 2).saturating_sub(1)]))
    }

    fn write_sz(root: HKEY, key: &str, name: Option<&str>, val: &str) -> bool {
        let (key, data, name) = (w(key), w(val), name.map(w));
        unsafe {
            RegSetKeyValueW(root, key.as_ptr(), name.as_ref().map_or(null(), |v| v.as_ptr()), REG_SZ, data.as_ptr().cast(),
                            (data.len() * 2) as u32) == 0
        }
    }

    #[cfg(test)]
    pub fn delete_tree(key: &str) {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, w(key).as_ptr()); }
    }

    #[cfg(test)]
    pub fn test_write(key: &str, v: &str) { write_sz(HKEY_CURRENT_USER, key, None, v); }

    #[cfg(test)]
    pub fn test_read(key: &str) -> Option<String> { read_sz(HKEY_CURRENT_USER, key, None) }

    const PROGID: &str = "DownloadManager.Torrent";
    const PROGID_MAGNET: &str = "DownloadManager.Magnet";

    /// The program an "open" command runs.
    fn command_exe(cmd: &str) -> String {
        let c = cmd.trim();
        match c.strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or("").to_owned(),
            None => c.split(' ').next().unwrap_or("").to_owned(),
        }
    }

    /// No other program handles it: no command, one of ours (maybe an older install path),
    /// or a program that is no longer there (e.g. uninstalled).
    fn free(cmd: Option<String>) -> bool {
        match cmd {
            None => true,
            Some(c) if c.trim().is_empty() => true,
            Some(c) => c.to_ascii_lowercase().contains("downloadmanager.exe") || !std::path::Path::new(&command_exe(&c)).exists(),
        }
    }

    /// Paths of the registry entries; tests point them at a scratch key.
    pub struct Places<'a> {
        /// Where classes are written, under HKCU ("Software\Classes\").
        pub classes: &'a str,
        /// Where the merged view is read to find other programs (HKCR, "").
        pub read_root: HKEY,
        pub read_base: &'a str,
        /// Our "Default apps" capabilities key and the RegisteredApplications key, under HKCU.
        pub caps: &'a str,
        pub registered: &'a str,
    }

    /// Registers magnet: and .torrent for `exe`: our ProgIDs, "Open with" entries and the capabilities that
    /// list the app in Windows "Default apps" are always kept up to date; the default handler is only taken
    /// when no other existing program has it (the user's choice in "Default apps" wins either way).
    /// Returns whether anything was written.
    pub fn sync_torrent_assoc(exe: &str, p: &Places) -> bool {
        let open = format!("\"{exe}\" \"%1\"");
        let icon = format!("\"{exe}\",0");
        let mut changed = false;
        let mut set = |key: &str, name: Option<&str>, val: &str| {
            if read_sz(HKEY_CURRENT_USER, key, name).as_deref() != Some(val) {
                changed |= write_sz(HKEY_CURRENT_USER, key, name, val);
            }
        };
        let c = p.classes;
        set(&format!("{c}{PROGID}"), None, "Torrent dosyası");
        set(&format!("{c}{PROGID}\\DefaultIcon"), None, &icon);
        set(&format!("{c}{PROGID}\\shell\\open\\command"), None, &open);
        set(&format!("{c}{PROGID_MAGNET}"), None, "Magnet bağlantısı");
        set(&format!("{c}{PROGID_MAGNET}"), Some("URL Protocol"), "");
        set(&format!("{c}{PROGID_MAGNET}\\DefaultIcon"), None, &icon);
        set(&format!("{c}{PROGID_MAGNET}\\shell\\open\\command"), None, &open);
        set(&format!("{c}.torrent\\OpenWithProgids"), Some(PROGID), "");
        set(&format!("{c}magnet\\OpenWithProgids"), Some(PROGID_MAGNET), "");
        // Windows "Default apps" (Settings > Apps > Default apps > Download Manager).
        let caps = p.caps;
        set(caps, Some("ApplicationName"), "Download Manager");
        set(caps, Some("ApplicationDescription"), "İndirme yöneticisi: HTTP, video ve BitTorrent indirmeleri");
        set(&format!("{caps}\\FileAssociations"), Some(".torrent"), PROGID);
        set(&format!("{caps}\\URLAssociations"), Some("magnet"), PROGID_MAGNET);
        set(p.registered, Some("DownloadManager"), caps);
        let (rr, rb) = (p.read_root, p.read_base);
        let cur = read_sz(rr, &format!("{rb}.torrent"), None).filter(|v| !v.trim().is_empty());
        let torrent_free = match cur {
            None => true,
            Some(v) if v == PROGID => true,
            Some(v) => free(read_sz(rr, &format!("{rb}{v}\\shell\\open\\command"), None)),
        };
        if torrent_free {
            set(&format!("{c}.torrent"), None, PROGID);
            set(&format!("{c}.torrent"), Some("Content Type"), "application/x-bittorrent");
        }
        if free(read_sz(rr, &format!("{rb}magnet\\shell\\open\\command"), None)) {
            set(&format!("{c}magnet"), None, "URL:Magnet bağlantısı");
            set(&format!("{c}magnet"), Some("URL Protocol"), "");
            set(&format!("{c}magnet\\DefaultIcon"), None, &icon);
            set(&format!("{c}magnet\\shell\\open\\command"), None, &open);
        }
        if changed {
            unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as _, SHCNF_IDLIST, null(), null()); }
        }
        changed
    }

    pub fn dark_mode() -> bool {
        read_dword("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme") == Some(0)
    }

    /// Windows accent colour as #rrggbb (the registry keeps it as 0xAABBGGRR).
    pub fn accent() -> Option<String> {
        let v = read_dword("Software\\Microsoft\\Windows\\DWM", "AccentColor")?;
        Some(format!("#{:02x}{:02x}{:02x}", v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff))
    }
}

/// Opens a file, folder or web page with its default program.
pub fn open(target: &str) -> bool {
    #[cfg(windows)]
    { win::shell("open", target, None) }
    #[cfg(not(windows))]
    { std::process::Command::new("xdg-open").arg(target).spawn().is_ok() }
}

/// Shows the "Open with" chooser for a file.
pub fn open_with(file: &str) -> bool {
    #[cfg(windows)]
    { win::shell("open", "rundll32.exe", Some(&format!("shell32.dll,OpenAs_RunDLL {file}"))) }
    #[cfg(not(windows))]
    { open(file) }
}

/// Opens the folder with the file selected.
pub fn reveal(file: &str) {
    #[cfg(windows)]
    {
        if std::path::Path::new(file).exists() {
            let _ = std::process::Command::new("explorer").arg(format!("/select,{file}")).spawn();
        } else if let Some(dir) = std::path::Path::new(file).parent() {
            open(&dir.to_string_lossy());
        }
    }
    #[cfg(not(windows))]
    { if let Some(dir) = std::path::Path::new(file).parent() { open(&dir.to_string_lossy()); } }
}

/// Windows file properties dialog.
pub fn properties(file: &str) -> bool {
    #[cfg(windows)]
    { win::shell("properties", file, None) }
    #[cfg(not(windows))]
    { let _ = file; false }
}

pub fn set_autostart(on: bool) {
    #[cfg(windows)]
    win::set_autostart(on);
    #[cfg(not(windows))]
    let _ = on;
}

/// Keeps the Run entry in step with the setting, and pointing at this exe (it may have moved).
pub fn sync_autostart(on: bool) {
    #[cfg(windows)]
    {
        let want = std::env::current_exe().ok().map(|e| format!("\"{}\" --minimized", e.display()));
        let have = win::autostart_command();
        if on && have != want { win::set_autostart(true); }
        if !on && have.is_some() { win::set_autostart(false); }
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// Opens magnet: links and .torrent files with this exe (HKCU, no admin rights needed). Like
/// `sync_autostart`, run at every start so the entries follow the exe if it moves. A torrent program the
/// user already has stays the default; we are still offered under "Open with" and in "Default apps".
pub fn sync_torrent_assoc() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::HKEY_CLASSES_ROOT;
        if let Ok(exe) = std::env::current_exe() {
            win::sync_torrent_assoc(&exe.to_string_lossy(), &win::Places {
                classes: "Software\\Classes\\",
                read_root: HKEY_CLASSES_ROOT,
                read_base: "",
                caps: "Software\\DownloadManager\\Capabilities",
                registered: "Software\\RegisteredApplications",
            });
        }
    }
}

pub fn theme() -> serde_json::Value {
    #[cfg(windows)]
    { serde_json::json!({ "dark": win::dark_mode(), "accent": win::accent() }) }
    #[cfg(not(windows))]
    { serde_json::json!({ "dark": false, "accent": null }) }
}

#[cfg(all(test, windows))]
mod tests {
    use super::win;
    use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

    const ROOT: &str = "Software\\DownloadManagerAssocTest";
    const BASE: &str = "Software\\DownloadManagerAssocTest\\";

    fn places() -> win::Places<'static> {
        win::Places {
            classes: BASE,
            read_root: HKEY_CURRENT_USER,
            read_base: BASE,
            caps: "Software\\DownloadManagerAssocTest\\Caps",
            registered: "Software\\DownloadManagerAssocTest\\Registered",
        }
    }

    #[test]
    fn torrent_assoc_in_scratch_key() {
        win::delete_tree(ROOT);
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        assert!(win::sync_torrent_assoc(&exe, &places()));
        assert!(!win::sync_torrent_assoc(&exe, &places()), "second run must not rewrite");
        assert_eq!(win::test_read(&format!("{BASE}.torrent")).as_deref(), Some("DownloadManager.Torrent"));
        assert!(win::test_read(&format!("{BASE}magnet\\shell\\open\\command")).unwrap().contains(&exe));

        // Another existing program owns .torrent and magnet: they stay its; ours are still registered.
        win::delete_tree(ROOT);
        let other = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
        win::test_write(&format!("{BASE}.torrent"), "Other.Torrent");
        win::test_write(&format!("{BASE}Other.Torrent\\shell\\open\\command"), &format!("\"{other}\" \"%1\""));
        win::test_write(&format!("{BASE}magnet\\shell\\open\\command"), &format!("\"{other}\" \"%1\""));
        win::sync_torrent_assoc(&exe, &places());
        assert_eq!(win::test_read(&format!("{BASE}.torrent")).as_deref(), Some("Other.Torrent"));
        assert!(!win::test_read(&format!("{BASE}magnet\\shell\\open\\command")).unwrap().contains(&exe));
        assert!(win::test_read(&format!("{BASE}DownloadManager.Torrent\\shell\\open\\command")).unwrap().contains(&exe));

        // That program is uninstalled (its exe is gone): we take over.
        win::test_write(&format!("{BASE}Other.Torrent\\shell\\open\\command"), "\"C:\\NoSuchDir\\other.exe\" \"%1\"");
        win::test_write(&format!("{BASE}magnet\\shell\\open\\command"), "\"C:\\NoSuchDir\\other.exe\" \"%1\"");
        win::sync_torrent_assoc(&exe, &places());
        assert_eq!(win::test_read(&format!("{BASE}.torrent")).as_deref(), Some("DownloadManager.Torrent"));
        assert!(win::test_read(&format!("{BASE}magnet\\shell\\open\\command")).unwrap().contains(&exe));
        win::delete_tree(ROOT);
    }
}
