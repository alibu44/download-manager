//! Small desktop integrations: opening files, start with Windows, the Windows colour theme.

#[cfg(windows)]
mod win {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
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

pub fn theme() -> serde_json::Value {
    #[cfg(windows)]
    { serde_json::json!({ "dark": win::dark_mode(), "accent": win::accent() }) }
    #[cfg(not(windows))]
    { serde_json::json!({ "dark": false, "accent": null }) }
}
