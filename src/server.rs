//! Local HTTP API on 127.0.0.1 used by the app window and the browser extension.
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::engine::{is_video_page, AddReq, Manager};

pub const PORT: u16 = 52931;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
// Fixed ID derived from the "key" in extension/manifest.json.
const EXTENSION_ID: &str = "mgbbnbmokfiogmbbaobakhmfgmcagfbe";

const INDEX_HTML: &str = include_str!("../ui/index.html");
const PROGRESS_HTML: &str = include_str!("../ui/progress.html");
const SEARCH_JS: &str = include_str!("../ui/search.js");
// The three small animations of the extension set-up guide (drawn by tools/rehber_gif.py).
const GUIDE_GIFS: [&[u8]; 4] = [include_bytes!("../ui/guide/adim1.gif"), include_bytes!("../ui/guide/adim2.gif"),
                                include_bytes!("../ui/guide/adim3.gif"), include_bytes!("../ui/guide/adim4.gif")];

/// Browsers the guide can open: (key, name, address of the extensions page, places the exe may be).
/// The page cannot be opened for the user: Chromium ignores chrome:// addresses given on the command line
/// (tried with Brave: a new tab opens instead), so the guide shows the way through the menu.
/// Opera and Vivaldi accept chrome://extensions typed into the address bar as well.
const BROWSERS: [(&str, &str, &str, &[(&str, &str)]); 5] = [
    ("chrome", "Google Chrome", "chrome://extensions/", &[("ProgramFiles", r"Google\Chrome\Application\chrome.exe"),
        ("ProgramFiles(x86)", r"Google\Chrome\Application\chrome.exe"), ("LOCALAPPDATA", r"Google\Chrome\Application\chrome.exe")]),
    ("brave", "Brave", "brave://extensions/", &[("ProgramFiles", r"BraveSoftware\Brave-Browser\Application\brave.exe"),
        ("ProgramFiles(x86)", r"BraveSoftware\Brave-Browser\Application\brave.exe"),
        ("LOCALAPPDATA", r"BraveSoftware\Brave-Browser\Application\brave.exe")]),
    ("edge", "Microsoft Edge", "edge://extensions/", &[("ProgramFiles(x86)", r"Microsoft\Edge\Application\msedge.exe"),
        ("ProgramFiles", r"Microsoft\Edge\Application\msedge.exe")]),
    ("opera", "Opera", "opera://extensions", &[("LOCALAPPDATA", r"Programs\Opera\opera.exe"), ("ProgramFiles", r"Opera\opera.exe")]),
    ("vivaldi", "Vivaldi", "vivaldi://extensions", &[("LOCALAPPDATA", r"Vivaldi\Application\vivaldi.exe"),
        ("ProgramFiles", r"Vivaldi\Application\vivaldi.exe")]),
];

fn browser_exe(places: &[(&str, &str)]) -> Option<std::path::PathBuf> {
    places.iter().filter_map(|(var, rel)| std::env::var_os(var).map(|b| std::path::PathBuf::from(b).join(rel))).find(|p| p.is_file())
}

/// The folder the browser loads the extension from: next to the exe (installed), else the project's (dev build).
fn extension_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).take(4).map(|d| d.join("extension")).find(|d| d.join("manifest.json").is_file())
}

/// Left behind the first time our extension talks to the app: the guide then knows it is installed.
fn ext_marker() -> std::path::PathBuf { crate::engine::app_dir().join("extension_seen") }

pub type Callback = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct AppState {
    pub manager: Arc<Manager>,
    pub on_show: Callback,
    pub on_quit: Callback,
    pub on_settings: Callback,
    /// A captured download waits for the user's answer: shows the window until it is answered.
    pub on_ask: Callback,
    pub on_answered: Callback,
    /// Opens the progress window of a download.
    pub on_progress: Arc<dyn Fn(String) + Send + Sync>,
    /// Origin of an extension waiting for the user to allow it.
    pub pending_pair: Arc<std::sync::Mutex<Option<String>>>,
    /// When (unix seconds) an allowed extension last talked to us; 0 = not since this start.
    pub ext_seen: Arc<std::sync::atomic::AtomicU64>,
    /// Started by the installer: the window opens the extension guide once.
    pub show_guide: Arc<std::sync::atomic::AtomicBool>,
}

impl AppState {
    fn waiting(&self) -> bool { self.manager.any_status("confirm") }

    /// After a download was added: ask about it, or show its progress window if it is already running.
    fn present(&self, id: &str, b: &Value) {
        let asked = b["show"].as_bool() == Some(true) || b["ask"].as_bool() == Some(true);
        match self.manager.get(id).map(|i| i.status).as_deref() {
            Some("confirm") => (self.on_ask)(),
            Some("paused" | "complete") | None => if asked { (self.on_show)(); },
            _ if b["quiet"].as_bool() == Some(true) => {}
            _ => if !self.progress(id) && asked { (self.on_show)(); },
        }
    }

    /// Opens the progress window if the user wants one per download.
    fn progress(&self, id: &str) -> bool {
        let on = self.manager.settings().progress_window;
        if on { (self.on_progress)(id.to_owned()); }
        on
    }
}

fn host_ok(h: &HeaderMap) -> bool {
    // Blocks DNS rebinding: only our own loopback names are accepted.
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    host == format!("127.0.0.1:{PORT}") || host == format!("localhost:{PORT}")
}

#[derive(PartialEq)]
enum Caller {
    /// The app's own window.
    App,
    /// A browser extension the user has allowed (built-in ID or paired).
    Extension,
    /// An extension that is not paired yet: may only ask to be paired.
    Unpaired(String),
    Other,
}

fn caller(h: &HeaderMap, m: &Manager) -> Caller {
    let o = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()).unwrap_or("");
    if o == format!("http://127.0.0.1:{PORT}") || o == format!("http://localhost:{PORT}") { return Caller::App; }
    let ext = o.strip_prefix("chrome-extension://").or_else(|| o.strip_prefix("moz-extension://"));
    match ext {
        // Store builds get a different ID per store, and Firefox a random one per install:
        // those are accepted only after the user confirms the pairing in the app window.
        Some(id) if id == EXTENSION_ID || m.settings().extension_origins.iter().any(|x| x == o) => Caller::Extension,
        Some(id) if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => Caller::Unpaired(o.to_owned()),
        _ => Caller::Other,
    }
}

fn reply(code: StatusCode, body: Value) -> Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

async fn api_get(State(st): State<AppState>, Path(name): Path<String>, h: HeaderMap) -> Response {
    if !host_ok(&h) { return reply(StatusCode::FORBIDDEN, json!({ "error": "forbidden" })); }
    match name.as_str() {
        "ping" => reply(StatusCode::OK, json!({ "app": "download-manager", "version": VERSION })),
        "list" => reply(StatusCode::OK, json!({ "items": st.manager.list() })),
        "settings" => reply(StatusCode::OK, json!(st.manager.settings())),
        "pairing" => reply(StatusCode::OK, json!({ "origin": *st.pending_pair.lock().unwrap() })),
        "theme" => reply(StatusCode::OK, crate::sys::theme()),
        "torrentstatus" => reply(StatusCode::OK, st.manager.torrent_status()),
        "extguide" => {
            use std::sync::atomic::Ordering::Relaxed;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let seen = st.ext_seen.load(Relaxed);
            let browsers: Vec<Value> = BROWSERS.iter().filter(|b| browser_exe(b.3).is_some())
                .map(|b| json!({ "key": b.0, "name": b.1, "page": b.2.trim_end_matches('/') })).collect();
            reply(StatusCode::OK, json!({
                "browsers": browsers,
                "path": extension_dir().map(|p| p.to_string_lossy().into_owned()),
                // Talked to us in the last two minutes (the extension checks in every minute).
                "connected": seen != 0 && now.saturating_sub(seen) < 130,
                "everConnected": seen != 0 || ext_marker().exists(),
                "auto": st.show_guide.swap(false, Relaxed),
            }))
        }
        _ => reply(StatusCode::NOT_FOUND, json!({ "error": "not found" })),
    }
}

async fn api_post(State(st): State<AppState>, Path(name): Path<String>, h: HeaderMap, body: Bytes) -> Response {
    // Only the app's own page and our extension may change anything;
    // other web pages cannot forge the Origin header.
    if !host_ok(&h) { return reply(StatusCode::FORBIDDEN, json!({ "error": "forbidden" })); }
    let who = caller(&h, &st.manager);
    if who == Caller::Extension {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        if st.ext_seen.swap(now, std::sync::atomic::Ordering::Relaxed) == 0 && !ext_marker().exists() {
            let _ = std::fs::write(ext_marker(), b"1");
        }
    }
    if name == "pair" {
        return match who {
            Caller::App | Caller::Extension => reply(StatusCode::OK, json!({ "paired": true })),
            Caller::Unpaired(origin) => {
                *st.pending_pair.lock().unwrap() = Some(origin);
                (st.on_show)();
                reply(StatusCode::OK, json!({ "paired": false }))
            }
            Caller::Other => reply(StatusCode::FORBIDDEN, json!({ "error": "forbidden" })),
        };
    }
    if who != Caller::App && who != Caller::Extension { return reply(StatusCode::FORBIDDEN, json!({ "error": "forbidden" })); }
    // These decide what gets downloaded where, so only the app's own window may call them:
    // an extension must not be able to approve its own downloads or pairing.
    if who != Caller::App && matches!(name.as_str(), "confirm" | "pairok" | "settings" | "choosefolder" | "quit" | "open" | "openwith"
        | "properties" | "rename" | "move" | "organize" | "redownload" | "opendata" | "opencat" | "remove" | "removecompleted"
        | "torrentinfo" | "torrentconfirm" | "torrentfiles" | "torrenttrackers" | "torrentoptions" | "extguideopen" | "extguideshow" | "progress" | "item" | "updatetrackers") {
        return reply(StatusCode::FORBIDDEN, json!({ "error": "forbidden" }));
    }
    let mut b: Value = if body.is_empty() { json!({}) } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e.to_string() })),
        }
    };
    // Nothing a browser hands over starts without the confirmation dialog, whatever the extension sent.
    if who == Caller::Extension && ((name == "add" && b["format"].is_null()) || name == "torrentadd") {
        if let Some(o) = b.as_object_mut() { o.insert("ask".into(), json!(true)); }
    }
    // The extension asks for the window right after handing over a torrent: that is still the question's window.
    if who == Caller::Extension && name == "show" && st.waiting() {
        (st.on_ask)();
        return reply(StatusCode::OK, json!({ "ok": true }));
    }
    match route(&st, &name, &b).await {
        Ok(v) => reply(StatusCode::OK, v),
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

fn shell_open(target: &str) { crate::sys::open(target); }

fn ids(b: &Value) -> Vec<String> {
    b["ids"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

async fn route(st: &AppState, name: &str, b: &Value) -> Result<Value, String> {
    let m = &st.manager;
    let s = |k: &str| b[k].as_str().unwrap_or("").to_owned();
    match name {
        "add" => {
            let format = match &b["format"] {
                Value::Null => None,
                f @ Value::Object(_) => Some(f.clone()),
                _ => return Err("bad format".into()),
            };
            let id = m.add(AddReq {
                url: s("url"), filename: b["filename"].as_str().map(str::to_owned), referer: s("referer"),
                cookies: s("cookies"), user_agent: s("userAgent"), description: s("description"),
                parent_page: s("parentPage"), format, title: b["title"].as_str().map(str::to_owned),
                ask: b["ask"].as_bool() == Some(true), size: b["size"].as_u64().unwrap_or(0),
            })?;
            st.present(&id, b);
            Ok(json!({ "id": id }))
        }
        "torrentadd" => {
            let id = m.torrent_add(b).await?;
            st.present(&id, b);
            Ok(json!({ "id": id }))
        }
        "item" => m.detail(&s("id")).ok_or_else(|| "İndirme bulunamadı".into()),
        "progress" => { (st.on_progress)(s("id")); Ok(json!({ "ok": true })) }
        "updatetrackers" => Ok(json!({ "count": m.update_trackers().await? })),
        "torrentinfo" => m.torrent_info(b).await,
        "torrentconfirm" => {
            m.torrent_confirm(b)?;
            if b["start"].as_bool() == Some(true) { st.progress(&s("id")); }
            (st.on_answered)();
            Ok(json!({ "ok": true }))
        }
        "torrentfiles" => { m.torrent_files(b).await?; Ok(json!({ "ok": true })) }
        "torrenttrackers" => { m.torrent_trackers(b).await?; Ok(json!({ "ok": true })) }
        "torrentoptions" => { m.torrent_options(b)?; Ok(json!({ "ok": true })) }
        "pairok" => {
            let origin = st.pending_pair.lock().unwrap().take();
            if let (Some(o), Some(true)) = (origin, b["allow"].as_bool()) { m.allow_origin(&o); }
            Ok(json!({ "ok": true }))
        }
        "confirm" => {
            m.confirm(&s("id"), &s("fileName"), &s("folder"), b["start"].as_bool() == Some(true));
            if b["start"].as_bool() == Some(true) { st.progress(&s("id")); }
            (st.on_answered)();
            Ok(json!({ "ok": true }))
        }
        "formats" => {
            let url = s("url");
            if !url.starts_with("http://") && !url.starts_with("https://") { return Err("Not a supported video page".into()); }
            crate::ytdl::formats(&url).await
        }
        "isvideo" => Ok(json!({ "video": is_video_page(&s("url")) })),
        "resume" => {
            let all = ids(b);
            for i in &all { m.resume(i); }
            // One download was started by hand; resuming many must not cover the screen with windows.
            if let [one] = all.as_slice() { if m.get(one).is_some_and(|i| i.status != "complete") { st.progress(one); } }
            Ok(json!({ "ok": true }))
        }
        "stop" => { for i in ids(b) { m.stop(&i); } Ok(json!({ "ok": true })) }
        "stopall" => { m.stop_all(); Ok(json!({ "ok": true })) }
        "remove" => {
            let del = b["deleteFile"].as_bool() == Some(true);
            let waiting = st.waiting();
            for i in ids(b) { m.remove(&i, del).await; }
            if waiting { (st.on_answered)(); }
            Ok(json!({ "ok": true }))
        }
        "removecompleted" => { m.remove_completed(); Ok(json!({ "ok": true })) }
        "open" | "openwith" | "properties" => {
            let it = m.get(&s("id")).ok_or("İndirme bulunamadı")?;
            if b["folder"].as_bool() == Some(true) {
                if it.path.is_empty() {
                    let folder = it.folder.clone();
                    let folder = if folder.is_empty() { m.settings().folder } else { folder };
                    shell_open(&folder);
                } else {
                    let exists = std::path::Path::new(&it.path).exists();
                    crate::sys::reveal(&if exists { it.path.clone() } else { format!("{}.part", it.path) });
                }
                return Ok(json!({ "ok": true }));
            }
            if it.status != "complete" && it.status != "seeding" { return Err("İndirme henüz tamamlanmadı".into()); }
            if it.path.is_empty() || !std::path::Path::new(&it.path).exists() {
                return Err("Dosya diskte bulunamadı (taşınmış ya da silinmiş olabilir)".into());
            }
            let ok = match name {
                "openwith" => crate::sys::open_with(&it.path),
                "properties" => crate::sys::properties(&it.path),
                _ => crate::sys::open(&it.path),
            };
            if !ok && name == "open" { crate::sys::open_with(&it.path); }
            Ok(json!({ "ok": true }))
        }
        "rename" => { m.rename(&s("id"), &s("name"))?; Ok(json!({ "ok": true })) }
        "move" => {
            let folder = match b["folder"].as_str() {
                Some(f) if !f.is_empty() => Some(f.to_owned()),
                _ => rfd::AsyncFileDialog::new().set_directory(m.settings().folder).pick_folder().await
                    .map(|h| h.path().to_string_lossy().into_owned()),
            };
            let Some(folder) = folder else { return Ok(json!({ "moved": 0 })) };
            let mut moved = 0;
            for i in ids(b) { m.move_to(&i, &folder)?; moved += 1; }
            Ok(json!({ "moved": moved }))
        }
        "organize" => Ok(json!({ "moved": m.organize_completed() })),
        "redownload" => {
            let all = ids(b);
            for i in &all { m.redownload(i); }
            if let [one] = all.as_slice() { st.progress(one); }
            Ok(json!({ "ok": true }))
        }
        "resumeall" => {
            let all: Vec<String> = m.list().iter().filter(|v| matches!(v["status"].as_str(), Some("paused" | "error")))
                .filter_map(|v| v["id"].as_str().map(str::to_owned)).collect();
            for i in all { m.resume(&i); }
            Ok(json!({ "ok": true }))
        }
        "opencat" => {
            let set = m.settings();
            let key = s("key");
            let mut folder = std::path::PathBuf::from(&set.folder);
            if let Some(c) = set.categories.iter().find(|c| c.key == key) {
                if set.organize { folder = folder.join(crate::engine::safe_name(&c.folder)); }
            }
            let _ = std::fs::create_dir_all(&folder);
            shell_open(&folder.to_string_lossy());
            Ok(json!({ "ok": true }))
        }
        "opendata" => { shell_open(&crate::engine::app_dir().to_string_lossy()); Ok(json!({ "ok": true })) }
        "refresh" => {
            // The next link the browser hands over continues this download instead of starting a new one.
            let page = m.await_refresh(&s("id")).ok_or("This download cannot be refreshed")?;
            let web = page.starts_with("http://") || page.starts_with("https://");
            if web { shell_open(&page); }
            Ok(json!({ "opened": web }))
        }
        "settings" => { let r = m.save_settings(b); (st.on_settings)(); Ok(json!(r)) }
        "choosefolder" => {
            let f = rfd::AsyncFileDialog::new().set_directory(m.settings().folder).pick_folder().await;
            Ok(json!({ "folder": f.map(|h| h.path().to_string_lossy().into_owned()) }))
        }
        "show" => { (st.on_show)(); Ok(json!({ "ok": true })) }
        // The guide's "open <browser>" button: starts the browser (a new window or tab).
        "extguideopen" => {
            let key = s("browser");
            let b = BROWSERS.iter().find(|b| b.0 == key).ok_or("Bilinmeyen tarayıcı")?;
            let exe = browser_exe(b.3).ok_or("Tarayıcı bu bilgisayarda bulunamadı")?;
            std::process::Command::new(exe).spawn().map_err(|e| format!("Tarayıcı açılamadı: {e}"))?;
            Ok(json!({ "ok": true }))
        }
        // A second start with --ext-guide (the installer) asks the running app to show the guide.
        "extguideshow" => {
            st.show_guide.store(true, std::sync::atomic::Ordering::Relaxed);
            (st.on_show)();
            Ok(json!({ "ok": true }))
        }
        "quit" => { (st.on_quit)(); Ok(json!({ "ok": true })) }
        _ => Err("unknown endpoint".into()),
    }
}

async fn static_file(uri: Uri, h: HeaderMap) -> Response {
    if !host_ok(&h) { return reply(StatusCode::FORBIDDEN, json!({ "error": "forbidden" })); }
    let (ctype, body): (&str, &'static [u8]) = match uri.path() {
        "/" | "/index.html" => ("text/html; charset=utf-8", INDEX_HTML.as_bytes()),
        "/progress.html" => ("text/html; charset=utf-8", PROGRESS_HTML.as_bytes()),
        "/search.js" => ("text/javascript; charset=utf-8", SEARCH_JS.as_bytes()),
        "/guide/adim1.gif" => ("image/gif", GUIDE_GIFS[0]),
        "/guide/adim2.gif" => ("image/gif", GUIDE_GIFS[1]),
        "/guide/adim3.gif" => ("image/gif", GUIDE_GIFS[2]),
        "/guide/adim4.gif" => ("image/gif", GUIDE_GIFS[3]),
        _ => return reply(StatusCode::NOT_FOUND, json!({ "error": "not found" })),
    };
    ([(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "no-store")], body).into_response()
}

pub async fn serve(listener: std::net::TcpListener, st: AppState) {
    let app = Router::new().route("/api/:name", get(api_get).post(api_post)).fallback(get(static_file)).with_state(st);
    let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
    let _ = axum::serve(listener, app).await;
}
