//! Desktop entry point: local API + app window + tray icon.
#![windows_subsystem = "windows"]

mod engine;
mod server;
mod sys;
mod torrent;
mod ytdl;

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use wry::{WebView, WebViewBuilder};

use server::PORT;

enum UserEvent {
    Show,
    Quit,
    ToggleAutostart,
    SyncTray,
    /// Show the window for a question about a captured download; it goes away again once answered.
    Ask,
    Answered,
    /// Open (or bring forward) the progress window of a download.
    Progress(String),
    /// A download finished.
    Done(String),
    /// Messages of a progress window's page: its id and "close", "title:..." or "height:...".
    Page(String, String),
}

/// The small window of one download, like IDM's "Download status". The webview goes first: it lives in the window.
struct Progress {
    webview: WebView,
    window: Window,
}

fn open_progress(target: &EventLoopWindowTarget<UserEvent>, proxy: EventLoopProxy<UserEvent>, id: &str, nth: usize) -> Option<Progress> {
    let window = WindowBuilder::new()
        .with_title("Download Manager")
        .with_inner_size(LogicalSize::new(540.0, 330.0))
        .with_min_inner_size(LogicalSize::new(420.0, 200.0))
        .with_window_icon(tao::window::Icon::from_rgba(icon_rgba(48), 48, 48).ok())
        .with_visible(false)
        .build(target).ok()?;
    if let Some(m) = window.current_monitor().or_else(|| window.primary_monitor()) {
        // Centred; further windows step down and right so they do not hide each other.
        let sf = m.scale_factor();
        let (ms, mp): (LogicalSize<f64>, LogicalPosition<f64>) = (m.size().to_logical(sf), m.position().to_logical(sf));
        let step = (nth % 8) as f64 * 28.0;
        window.set_outer_position(LogicalPosition::new(mp.x + ((ms.width - 540.0) / 2.0).max(0.0) + step, mp.y + ((ms.height - 460.0) / 2.0).max(0.0) + step));
    }
    let key = id.to_owned();
    let builder = WebViewBuilder::new()
        .with_url(format!("http://127.0.0.1:{PORT}/progress.html?id={id}"))
        .with_ipc_handler(move |r| { let _ = proxy.send_event(UserEvent::Page(key.clone(), r.body().clone())); });
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window).ok()?;
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox()?).ok()?
    };
    Some(Progress { webview, window })
}

/// Shows a window in front of the browser that sent the download.
fn bring_forward(window: &Window) {
    window.set_visible(true);
    window.set_minimized(false);
    fit_on_screen(window);
    window.set_always_on_top(true);
    window.set_always_on_top(false);
    window.set_focus();
}

/// Room left for the taskbar under the window.
const TASKBAR: f64 = 56.0;

/// Keeps the window inside the screen it is on: shrinks it if it is taller or wider than the screen
/// (high DPI scaling on small screens) and moves it back if it hangs off an edge, so the buttons of
/// the dialogs inside it are always reachable.
fn fit_on_screen(window: &Window) {
    if window.is_maximized() { return; }
    let Some(mon) = window.current_monitor().or_else(|| window.primary_monitor()) else { return };
    let sf = mon.scale_factor();
    let ms: LogicalSize<f64> = mon.size().to_logical(sf);
    let mp: LogicalPosition<f64> = mon.position().to_logical(sf);
    let (aw, ah) = (ms.width - 16.0, ms.height - TASKBAR - 16.0);
    let outer: LogicalSize<f64> = window.outer_size().to_logical(sf);
    let inner: LogicalSize<f64> = window.inner_size().to_logical(sf);
    let (fw, fh) = (outer.width - inner.width, outer.height - inner.height); // frame + title bar
    let (w, h) = (outer.width.min(aw), outer.height.min(ah));
    if w < outer.width || h < outer.height {
        window.set_inner_size(LogicalSize::new(w - fw, h - fh));
    }
    let Ok(pos) = window.outer_position() else { return };
    let pos: LogicalPosition<f64> = pos.to_logical(sf);
    let off = pos.x < mp.x || pos.y < mp.y || pos.x + w > mp.x + ms.width || pos.y + h > mp.y + ms.height - TASKBAR;
    if off {
        window.set_outer_position(LogicalPosition::new(mp.x + (ms.width - w) / 2.0, mp.y + ((ms.height - TASKBAR - h) / 2.0).max(0.0)));
    }
}

fn http(request: &str) -> Option<String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], PORT));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    s.write_all(request.as_bytes()).ok()?;
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    Some(out)
}

fn already_running() -> bool {
    http(&format!("GET /api/ping HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nConnection: close\r\n\r\n"))
        .is_some_and(|r| r.contains("download-manager"))
}

fn ask_existing_to_show() {
    http(&format!("POST /api/show HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nOrigin: http://127.0.0.1:{PORT}\r\n\
                   Content-Length: 0\r\nConnection: close\r\n\r\n"));
}

/// A magnet link or .torrent (file or web address) given on the command line, e.g. by Windows when the
/// user opens one: as a /api/torrentadd body.
fn torrent_arg() -> Option<serde_json::Value> {
    let a = std::env::args().skip(1).find(|a| {
        let l = a.to_ascii_lowercase();
        l.starts_with("magnet:") || l.ends_with(".torrent")
    })?;
    let l = a.to_ascii_lowercase();
    if l.starts_with("magnet:") || l.starts_with("http://") || l.starts_with("https://") {
        return Some(serde_json::json!({ "source": a, "ask": true }));
    }
    use base64::Engine as _;
    let bytes = std::fs::read(&a).ok().filter(|b| b.len() <= 20 * 1024 * 1024)?;
    Some(serde_json::json!({ "fileB64": base64::engine::general_purpose::STANDARD.encode(bytes), "ask": true }))
}

/// Hands a torrent to the instance that is already running (it shows its confirmation dialog).
fn forward_torrent(body: &serde_json::Value) -> bool {
    let body = body.to_string();
    http(&format!("POST /api/torrentadd HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nOrigin: http://127.0.0.1:{PORT}\r\n\
                   Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()))
        .is_some_and(|r| r.starts_with("HTTP/1.1 200"))
}

/// Green disc with a white download arrow, drawn at any size.
fn icon_rgba(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let k = 64.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = ((x as f32 + 0.5) * k, (y as f32 + 0.5) * k);
            let d = ((fx - 32.0).powi(2) + (fy - 32.0).powi(2)).sqrt();
            if d > 30.0 { continue; }
            let white = (28.0..36.0).contains(&fx) && (12.0..36.0).contains(&fy)
                || (32.0..48.0).contains(&fy) && (fx - 32.0).abs() <= 48.0 - fy
                || (16.0..48.0).contains(&fx) && (50.0..54.0).contains(&fy);
            let c = if white { [255, 255, 255, 255] } else { [63, 174, 73, 255] };
            let i = ((y * size + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&c);
        }
    }
    px
}

fn main() {
    let minimized = std::env::args().any(|a| a == "--minimized");
    // The installer starts us with this: show the browser extension guide.
    let ext_guide = std::env::args().any(|a| a == "--ext-guide");
    let torrent = torrent_arg();
    if already_running() {
        match &torrent {
            Some(t) => { if !forward_torrent(t) { ask_existing_to_show(); } }
            None if ext_guide => {
                http(&format!("POST /api/extguideshow HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nOrigin: http://127.0.0.1:{PORT}\r\n\
                               Content-Length: 0\r\nConnection: close\r\n\r\n"));
            }
            None => if !minimized { ask_existing_to_show(); },
        }
        return;
    }
    let listener = match std::net::TcpListener::bind(("127.0.0.1", PORT)) {
        Ok(l) => l,
        Err(_) => {
            rfd::MessageDialog::new().set_title("Download Manager").set_level(rfd::MessageLevel::Error)
                .set_description(format!("Port {PORT} is in use by another program.")).show();
            return;
        }
    };
    listener.set_nonblocking(true).expect("nonblocking");

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let manager = {
        let _g = rt.enter();
        engine::Manager::new()
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let (p1, p2, p3) = (event_loop.create_proxy(), event_loop.create_proxy(), event_loop.create_proxy());
    let (p4, p5, p6, p7) = (event_loop.create_proxy(), event_loop.create_proxy(), event_loop.create_proxy(), event_loop.create_proxy());
    let page_proxy = event_loop.create_proxy();
    let _ = manager.on_done.set(Box::new(move |id| { let _ = p7.send_event(UserEvent::Done(id.to_owned())); }));
    rt.spawn(server::serve(listener, server::AppState {
        manager: manager.clone(),
        on_show: Arc::new(move || { let _ = p1.send_event(UserEvent::Show); }),
        on_quit: Arc::new(move || { let _ = p2.send_event(UserEvent::Quit); }),
        on_settings: Arc::new(move || { let _ = p3.send_event(UserEvent::SyncTray); }),
        on_ask: Arc::new(move || { let _ = p4.send_event(UserEvent::Ask); }),
        on_answered: Arc::new(move || { let _ = p5.send_event(UserEvent::Answered); }),
        on_progress: Arc::new(move |id| { let _ = p6.send_event(UserEvent::Progress(id)); }),
        pending_pair: Arc::default(),
        ext_seen: Arc::default(),
        show_guide: Arc::new(std::sync::atomic::AtomicBool::new(ext_guide)),
    }));

    if !std::env::current_exe().is_ok_and(|e| e.to_string_lossy().contains(r"\target\")) {
        // Dev builds leave the installed entries alone.
        sys::sync_autostart(manager.settings().autostart);
        sys::sync_torrent_assoc();
    }
    manager.start_torrents();
    if let Some(t) = torrent {
        let m = manager.clone();
        rt.spawn(async move { let _ = m.torrent_add(&t).await; });
    }
    // Start at a size that fits the screen (a 1080p laptop at 150% has only ~690 logical pixels of height).
    let (mut ww, mut wh) = (1150.0, 720.0);
    if let Some(m) = event_loop.primary_monitor() {
        let ms: LogicalSize<f64> = m.size().to_logical(m.scale_factor());
        ww = f64::min(ww, ms.width - 40.0);
        wh = f64::min(wh, ms.height - TASKBAR - 60.0);
    }
    let window = WindowBuilder::new()
        .with_title("Download Manager")
        .with_inner_size(LogicalSize::new(ww, wh))
        .with_min_inner_size(LogicalSize::new(640.0, 420.0))
        .with_window_icon(tao::window::Icon::from_rgba(icon_rgba(48), 48, 48).ok())
        .with_visible(!minimized)
        .build(&event_loop)
        .expect("window");
    fit_on_screen(&window);
    // WebView2 keeps its profile next to the exe by default, which is read-only under Program Files.
    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", engine::app_dir().join("webview2"));
    let builder = WebViewBuilder::new().with_url(format!("http://127.0.0.1:{PORT}/"));
    #[cfg(not(target_os = "linux"))]
    let _webview = builder.build(&window).expect("webview");
    // GTK needs the webview packed into the window's box (also the only way that works on Wayland).
    #[cfg(target_os = "linux")]
    let _webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().expect("vbox")).expect("webview")
    };

    let menu = Menu::new();
    let show_item = MenuItem::new("Download Manager'ı göster", true, None);
    let resume_item = MenuItem::new("Tüm indirmeleri sürdür", true, None);
    let stop_item = MenuItem::new("Tüm indirmeleri durdur", true, None);
    let folder_item = MenuItem::new("İndirme klasörünü aç", true, None);
    let auto_item = CheckMenuItem::new("Windows ile başlat (tepside)", true, manager.settings().autostart, None);
    let quit_item = MenuItem::new("Çıkış", true, None);
    let _ = menu.append_items(&[&show_item, &PredefinedMenuItem::separator(), &resume_item, &stop_item, &folder_item,
                                &PredefinedMenuItem::separator(), &auto_item, &PredefinedMenuItem::separator(), &quit_item]);
    let (show_id, quit_id) = (show_item.id().clone(), quit_item.id().clone());
    let (resume_id, stop_id, folder_id, auto_id) = (resume_item.id().clone(), stop_item.id().clone(), folder_item.id().clone(), auto_item.id().clone());
    let tray_manager = manager.clone();
    let tray_rt = rt.handle().clone();
    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Download Manager")
        .with_icon(tray_icon::Icon::from_rgba(icon_rgba(32), 32, 32).expect("icon"))
        .build()
        .expect("tray");
    let p = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if e.id == show_id { let _ = p.send_event(UserEvent::Show); }
        if e.id == quit_id { let _ = p.send_event(UserEvent::Quit); }
        if e.id == stop_id { tray_manager.stop_all(); }
        if e.id == folder_id { sys::open(&tray_manager.settings().folder); }
        if e.id == auto_id { let _ = p.send_event(UserEvent::ToggleAutostart); }
        if e.id == resume_id {
            let m = tray_manager.clone();
            tray_rt.spawn(async move {
                for v in m.list() {
                    if matches!(v["status"].as_str(), Some("paused" | "error")) {
                        if let Some(id) = v["id"].as_str() { m.resume(id); }
                    }
                }
            });
        }
    }));
    let p = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        let open = matches!(e, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
            | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. });
        if open { let _ = p.send_event(UserEvent::Show); }
    }));

    let mut progress: HashMap<String, Progress> = HashMap::new();
    // Downloads whose window was closed while they ran: the "complete" window still comes.
    let mut hidden: HashSet<String> = HashSet::new();
    let mut opened = 0usize;
    // The main window is only up to ask about a captured download.
    let mut asking = false;

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // Like IDM: closing the window keeps the app in the tray so browser downloads are still caught.
            Event::WindowEvent { event: WindowEvent::CloseRequested, window_id, .. } => {
                if window_id == window.id() {
                    asking = false;
                    window.set_visible(false);
                } else if let Some(id) = progress.iter().find(|(_, p)| p.window.id() == window_id).map(|(id, _)| id.clone()) {
                    let _ = page_proxy.send_event(UserEvent::Page(id, "close".into()));
                }
            }
            Event::UserEvent(UserEvent::Ask) => {
                if !window.is_visible() || window.is_minimized() { asking = true; }
                bring_forward(&window);
            }
            Event::UserEvent(UserEvent::Answered) => {
                if asking && manager.settings().progress_window && !manager.any_status("confirm") {
                    asking = false;
                    window.set_visible(false);
                }
            }
            Event::UserEvent(UserEvent::Progress(id)) => {
                hidden.remove(&id);
                if let Some(p) = progress.get(&id) {
                    bring_forward(&p.window);
                    let _ = p.webview.focus();
                } else if manager.get(&id).is_some() {
                    if let Some(p) = open_progress(target, page_proxy.clone(), &id, opened) {
                        opened += 1;
                        bring_forward(&p.window);
                        progress.insert(id, p);
                    }
                }
            }
            Event::UserEvent(UserEvent::Done(id)) => {
                let was_hidden = hidden.remove(&id);
                if was_hidden && manager.settings().done_window && manager.settings().progress_window {
                    let _ = page_proxy.send_event(UserEvent::Progress(id));
                }
            }
            Event::UserEvent(UserEvent::Page(id, m)) => {
                if m == "close" {
                    if manager.get(&id).is_some_and(|i| matches!(i.status.as_str(), "queued" | "starting" | "downloading" | "merging")) {
                        hidden.insert(id.clone());
                    }
                    progress.remove(&id);
                } else if let Some(p) = progress.get(&id) {
                    if let Some(t) = m.strip_prefix("title:") {
                        p.window.set_title(t);
                    } else if let Some(h) = m.strip_prefix("height:").and_then(|h| h.parse::<f64>().ok()) {
                        let w: LogicalSize<f64> = p.window.inner_size().to_logical(p.window.scale_factor());
                        p.window.set_inner_size(LogicalSize::new(w.width, h.clamp(160.0, 900.0)));
                        fit_on_screen(&p.window);
                    }
                }
            }
            Event::UserEvent(UserEvent::Show) => {
                asking = false;
                bring_forward(&window);
            }
            Event::UserEvent(UserEvent::ToggleAutostart) => {
                manager.save_settings(&serde_json::json!({ "autostart": auto_item.is_checked() }));
            }
            Event::UserEvent(UserEvent::SyncTray) => auto_item.set_checked(manager.settings().autostart),
            Event::UserEvent(UserEvent::Quit) => {
                manager.shutdown();
                std::thread::sleep(Duration::from_millis(400)); // let workers flush their buffers
                manager.save();
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
