//! BitTorrent downloads (magnet links and .torrent files) on top of librqbit.
//!
//! Torrents are ordinary items of the download list (`kind: "torrent"`); this module keeps one librqbit
//! session next to the list. The session is started only when the first torrent needs it, so people who
//! never use torrents get no listening port, DHT traffic or firewall prompt.
//!
//! Everything is added to the session from .torrent bytes: a magnet link is first resolved to its metadata
//! (kept in `<app dir>/torrents/<info hash>.torrent`), so the confirmation dialog can show the file list and
//! the tracker list can be extended freely. librqbit's own session store (with fast resume) keeps the
//! verified pieces, so a restart continues without checking the files again.
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::SeekFrom;
use std::net::{Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use futures_util::future::{BoxFuture, FutureExt, Shared};
use librqbit::api::{Api, TorrentIdOrHash};
use librqbit::dht::{DhtPersistenceConfig, Id20};
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerMode, ListenerOptions, Magnet,
    ManagedTorrent, Session, SessionOptions, SessionPersistenceConfig, TorrentStatsState,
};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::io::AsyncSeek;
use tokio_util::sync::CancellationToken;

use crate::engine::{
    app_dir, mark_downloaded, now, safe_name, unique_path, Item, Manager, Settings, DEFAULT_UA, TORRENT_CAT,
};

/// .torrent files bigger than this are refused (real ones are a few hundred KB at most).
const MAX_TORRENT_FILE: usize = 20 * 1024 * 1024;
const META_WAIT: Duration = Duration::from_secs(60);
const META_TIMEOUT_MSG: &str = "Torrent bilgisi 60 saniye içinde alınamadı (eş bulunamadı); aramaya devam ediliyor";

// ---------------------------------------------------------------------------------------------
// Data kept in the item
// ---------------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TFile {
    /// Index of the file in the torrent (what `onlyFiles` refers to).
    pub index: usize,
    /// Path inside the torrent, "/" separated.
    pub name: String,
    pub size: u64,
    pub done: u64,
    pub selected: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TorrentInfo {
    pub info_hash: String,
    pub metadata: bool,
    pub peers: u32,
    pub seeds: u32,
    pub uploaded: u64,
    pub up_speed: u64,
    pub ratio: f64,
    pub pieces: u32,
    pub pieces_have: u32,
    pub files: Vec<TFile>,
    pub trackers: Vec<String>,
    pub sequential: bool,
    /// Private torrent (BEP 27): no DHT, no extra trackers.
    pub private: bool,
    // ----- internal: kept in downloads.json, left out of /api/list -----
    /// Trackers from the magnet link, the add request and `torrenttrackers`, on top of the torrent's own.
    pub added_trackers: Vec<String>,
    /// Files to download; None = all.
    pub only_files: Option<Vec<usize>>,
    /// Folder the torrent's files are written to (librqbit's output folder).
    pub out_dir: String,
    /// `out_dir` was created for this torrent (removed with it when empty).
    pub own_dir: bool,
    /// Resumed by hand after it was complete: seeds regardless of the ratio limit.
    pub seed_forever: bool,
    /// Downloaded files got the "downloaded from the internet" mark.
    pub marked: bool,
}

const INTERNAL: &[&str] = &["addedTrackers", "onlyFiles", "outDir", "ownDir", "seedForever", "marked"];

pub fn is_active(status: &str) -> bool {
    matches!(status, "queued" | "starting" | "downloading" | "seeding")
}

/// Loading downloads.json: torrents that were running wait as "queued" until the engine is up.
pub fn on_load(it: &mut Item) {
    if is_active(&it.status) { it.status = "queued".into(); }
    if let Some(t) = it.torrent.as_mut() { t.peers = 0; t.seeds = 0; t.up_speed = 0; }
}

/// /api/list view of a torrent item.
pub fn public_view(o: &mut Map<String, Value>, s: &Settings, it: &Item) {
    let cat = if s.categories.iter().any(|c| c.key == TORRENT_CAT) {
        TORRENT_CAT.to_owned()
    } else {
        s.category_of(&it.file_name, false).map(|c| c.key.clone()).unwrap_or_default()
    };
    o.insert("category".into(), cat.into());
    if it.path.is_empty() {
        o.insert("targetFolder".into(), s.torrent_target(&it.folder).to_string_lossy().into_owned().into());
    }
    match o.get_mut("torrent").and_then(Value::as_object_mut) {
        Some(t) => { for k in INTERNAL { t.remove(*k); } }
        None => { o.insert("torrent".into(), json!({ "infoHash": "", "metadata": false, "files": [], "trackers": [] })); }
    }
}

// ---------------------------------------------------------------------------------------------
// .torrent parsing and building
// ---------------------------------------------------------------------------------------------

struct Meta {
    hash: String,
    name: String,
    files: Vec<TFile>,
    multi: bool,
    trackers: Vec<String>,
    private: bool,
    info_bytes: Vec<u8>,
    pieces: u32,
}

fn parse_meta(bytes: &[u8]) -> Result<Meta, String> {
    let t = librqbit::torrent_from_bytes(bytes).map_err(|e| format!("Geçersiz torrent dosyası: {e}"))?;
    let mut trackers: Vec<String> = Vec::new();
    for b in t.iter_announce() {
        if let Ok(s) = std::str::from_utf8(b.as_ref()) {
            if !trackers.iter().any(|x| x == s) { trackers.push(s.to_owned()); }
        }
    }
    let info_bytes = t.info.raw_bytes.as_ref().to_vec();
    let hash = t.info_hash.as_string();
    let multi = t.info.data.files.is_some();
    let private = t.info.data.private;
    let v = t.info.data.validate().map_err(|e| format!("Geçersiz torrent dosyası: {e}"))?;
    let files = v.iter_file_details().enumerate().filter(|(_, f)| !f.attrs().padding)
        .map(|(index, f)| TFile { index, name: f.filename.to_vec().join("/"), size: f.len, done: 0, selected: true })
        .collect();
    let name = v.name().map(|n| n.into_owned()).unwrap_or_else(|| hash.clone());
    Ok(Meta { hash, name, files, multi, trackers, private, info_bytes, pieces: v.lengths().total_pieces() })
}

fn bencode_str(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(format!("{}:", s.len()).as_bytes());
    out.extend_from_slice(s);
}

/// A .torrent with the given info dictionary and tracker list (one tracker per tier: all are announced to).
fn build_torrent(info: &[u8], trackers: &[String]) -> Vec<u8> {
    let mut o = b"d".to_vec();
    if let Some(first) = trackers.first() {
        bencode_str(&mut o, b"announce");
        bencode_str(&mut o, first.as_bytes());
        bencode_str(&mut o, b"announce-list");
        o.push(b'l');
        for t in trackers {
            o.push(b'l');
            bencode_str(&mut o, t.as_bytes());
            o.push(b'e');
        }
        o.push(b'e');
    }
    bencode_str(&mut o, b"info");
    o.extend_from_slice(info);
    o.push(b'e');
    o
}

/// Trackers librqbit can talk to (WebTorrent's wss:// trackers are not among them).
fn tracker_ok(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    (l.starts_with("udp://") || l.starts_with("http://") || l.starts_with("https://")) && reqwest::Url::parse(t).is_ok()
}

fn push_unique(v: &mut Vec<String>, t: &str) -> bool {
    let t = t.trim();
    if t.is_empty() || v.iter().any(|x| x == t) { return false; }
    v.push(t.to_owned());
    true
}

/// Every tracker a torrent is announced to: its own, the added ones and (public torrents) the extra ones.
fn all_trackers(own: &[String], added: &[String], private: bool, s: &Settings) -> Vec<String> {
    let mut v = Vec::new();
    for t in own.iter().chain(added) { push_unique(&mut v, t); }
    if s.auto_extra_trackers && !private {
        for t in s.extra_trackers.lines() { push_unique(&mut v, t); }
        if s.update_trackers { for t in list_trackers() { push_unique(&mut v, &t); } }
    }
    v.retain(|t| tracker_ok(t));
    v
}

/// The public "best trackers" list (tested daily by its maintainers), and a mirror of it.
const TRACKER_LISTS: [&str; 2] = ["https://raw.githubusercontent.com/ngosang/trackerslist/master/trackers_best.txt",
                                  "https://cdn.jsdelivr.net/gh/ngosang/trackerslist@master/trackers_best.txt"];
const LIST_AGE: Duration = Duration::from_secs(86_400);

fn list_path() -> PathBuf { torrent_dir().join("trackers.txt") }

/// The trackers of the last fetched list.
fn list_trackers() -> Vec<String> {
    std::fs::read_to_string(list_path()).map(|s| parse_list(&s)).unwrap_or_default()
}

fn parse_list(s: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in s.lines().map(str::trim).filter(|l| l.len() < 200 && tracker_ok(l)) { push_unique(&mut v, l); }
    v.truncate(40);
    v
}

fn list_age() -> Option<Duration> { std::fs::metadata(list_path()).ok()?.modified().ok()?.elapsed().ok() }

fn magnet_with_trackers(hash: &str, trackers: &[String]) -> String {
    let mut m = format!("magnet:?xt=urn:btih:{hash}");
    for t in trackers {
        m.push_str("&tr=");
        m.extend(utf8_percent_encode(t, NON_ALPHANUMERIC));
    }
    m
}

fn torrent_dir() -> PathBuf { app_dir().join("torrents") }
fn session_dir() -> PathBuf { torrent_dir().join("session") }
fn meta_path(hash: &str) -> PathBuf { torrent_dir().join(format!("{hash}.torrent")) }

fn read_meta(hash: &str) -> Option<(Vec<u8>, Meta)> {
    if hash.is_empty() { return None; }
    let b = std::fs::read(meta_path(hash)).ok()?;
    let m = parse_meta(&b).ok().filter(|m| m.hash == hash)?;
    Some((b, m))
}

fn bps(kb: u64) -> Option<NonZeroU32> {
    NonZeroU32::new(kb.saturating_mul(1024).min(u32::MAX as u64) as u32)
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_owned())).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

fn idx_list(v: &Value) -> Option<Vec<usize>> {
    let mut out: Vec<usize> = v.as_array()?.iter().filter_map(|x| x.as_u64().map(|n| n as usize)).collect();
    out.sort_unstable();
    out.dedup();
    Some(out)
}

fn hash_of_magnet(m: &str) -> Result<(String, Option<String>, Vec<String>), String> {
    let mg = Magnet::parse(m).map_err(|_| "Geçersiz magnet bağlantısı".to_owned())?;
    let h = mg.as_id20().ok_or("Bu magnet bağlantısı desteklenmiyor (yalnızca BitTorrent v1 bilgi özeti)")?;
    Ok((h.as_string(), mg.name.clone().filter(|n| !n.trim().is_empty()), mg.trackers.clone()))
}

fn is_http(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

fn decode_b64(s: &str) -> Result<Vec<u8>, String> {
    let s = s.split_once("base64,").map(|(_, b)| b).unwrap_or(s);
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let b = base64::engine::general_purpose::STANDARD.decode(s.as_bytes())
        .map_err(|_| "fileB64 geçerli bir base64 değil".to_owned())?;
    if b.len() > MAX_TORRENT_FILE { return Err("Torrent dosyası çok büyük".into()); }
    Ok(b)
}

fn err(e: impl std::fmt::Display) -> String { format!("{e:#}").chars().take(300).collect() }

// ---------------------------------------------------------------------------------------------
// Engine state
// ---------------------------------------------------------------------------------------------

pub(crate) struct Fetched {
    bytes: Vec<u8>,
    /// Peers met while resolving a magnet link: handed to the real download so it starts at once.
    peers: Vec<SocketAddr>,
}

type MetaFut = Shared<BoxFuture<'static, Result<Arc<Fetched>, String>>>;

/// Sequential download: an open (never read) file stream keeps librqbit fetching the pieces right after
/// its position first; it is moved to the first missing piece of the first unfinished file.
struct Seq {
    live: usize,
    file: usize,
    stream: Box<dyn AsyncSeek + Send + Unpin>,
}

#[derive(Default)]
struct Run {
    handle: Option<Arc<ManagedTorrent>>,
    /// Start in progress (metadata lookup, adding to the session).
    task: Option<(u64, CancellationToken)>,
    /// Upload counter of the current live session of the torrent (it restarts at 0 on every resume).
    last_up: u64,
    seq: Option<Seq>,
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineState {
    running: bool,
    port: Option<u16>,
    dht: bool,
    upnp: bool,
    error: String,
}

pub struct Torrents {
    rt: tokio::runtime::Handle,
    session: tokio::sync::Mutex<Option<Arc<Session>>>,
    current: Mutex<Option<Arc<Session>>>,
    runs: Mutex<HashMap<String, Run>>,
    inflight: Mutex<HashMap<String, (MetaFut, CancellationToken)>>,
    gen: AtomicU64,
    closing: AtomicBool,
    state: Mutex<EngineState>,
}

impl Torrents {
    /// Must be called inside the tokio runtime.
    pub fn new() -> Self {
        Torrents {
            rt: tokio::runtime::Handle::current(),
            session: tokio::sync::Mutex::new(None),
            current: Mutex::new(None),
            runs: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            gen: AtomicU64::new(1),
            closing: AtomicBool::new(false),
            state: Mutex::new(EngineState::default()),
        }
    }

    pub fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) { self.rt.spawn(f); }

    fn current(&self) -> Option<Arc<Session>> { self.current.lock().unwrap().clone() }

    fn handle(&self, id: &str) -> Option<Arc<ManagedTorrent>> {
        self.runs.lock().unwrap().get(id).and_then(|r| r.handle.clone())
    }
}

enum Src {
    Magnet { hash: String, link: String },
    Url { url: String, headers: HashMap<String, String> },
}

impl Src {
    fn key(&self) -> String {
        match self {
            Src::Magnet { hash, .. } => hash.clone(),
            Src::Url { url, .. } => url.clone(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Manager: torrent operations
// ---------------------------------------------------------------------------------------------

impl Manager {
    /// Called once at start-up: brings up the engine if the list has torrents, and the status poller.
    pub fn start_torrents(self: &Arc<Self>) {
        let me = self.clone();
        self.torrents.spawn(async move {
            me.clean_meta_files();
            let up = me.clone();
            me.torrents.spawn(async move {
                loop {
                    // Failed (no network yet after sign-in): try again soon, else look again in an hour.
                    let ok = !up.settings().update_trackers || list_age().is_some_and(|a| a < LIST_AGE)
                        || up.update_trackers().await.is_ok();
                    tokio::time::sleep(Duration::from_secs(if ok { 3600 } else { 300 })).await;
                }
            });
            let any = me.items.lock().unwrap().values().any(|i| i.kind == "torrent" && i.status != "confirm");
            if any { let _ = me.session().await; }
            me.poll_loop().await;
        });
    }

    /// .torrent copies that no list item uses any more (left by `torrentinfo` previews), after a day.
    fn clean_meta_files(&self) {
        let used: HashSet<String> = self.items.lock().unwrap().values()
            .filter_map(|i| i.torrent.as_ref().map(|t| format!("{}.torrent", t.info_hash))).collect();
        let Ok(rd) = std::fs::read_dir(torrent_dir()) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d > Duration::from_secs(86_400));
            if name.ends_with(".torrent") && !used.contains(&name) && old { let _ = std::fs::remove_file(e.path()); }
        }
    }

    pub fn torrent_status(&self) -> Value {
        let mut v = json!(self.torrents.state.lock().unwrap().clone());
        v["listTrackers"] = list_trackers().len().into();
        v["listAge"] = list_age().map(|a| a.as_secs()).into();
        v
    }

    /// Fetches the public tracker list; used by torrents that start from now on.
    pub async fn update_trackers(&self) -> Result<usize, String> {
        let mut last = String::new();
        for url in TRACKER_LISTS {
            let r = async {
                let r = self.client.get(url).timeout(Duration::from_secs(20)).send().await?.error_for_status()?;
                r.text().await
            }.await;
            match r {
                Ok(text) => {
                    let v = parse_list(&text);
                    // A page that is not a list (login page of a hotel network...) must not replace a good one.
                    if v.len() < 3 { last = "Liste boş geldi".into(); continue; }
                    let _ = std::fs::create_dir_all(torrent_dir());
                    std::fs::write(list_path(), v.join("\n")).map_err(err)?;
                    return Ok(v.len());
                }
                Err(e) => last = err(e),
            }
        }
        Err(format!("Tracker listesi alınamadı: {last}"))
    }

    // ----- session -----

    async fn create_session(&self) -> Result<Arc<Session>, String> {
        let s = self.settings();
        let dir = torrent_dir();
        let _ = std::fs::create_dir_all(&dir);
        let out = s.torrent_target("");
        let opts = |port: u16| SessionOptions {
            dht: s.torrent_dht.then(|| DhtSessionConfig {
                bootstrap_addrs: None,
                port: None,
                persistence: Some(DhtPersistenceConfig { dump_interval: None, config_filename: Some(dir.join("dht.json")) }),
            }),
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json { folder: Some(session_dir()) }),
            listen: Some(ListenerOptions {
                mode: ListenerMode::TcpOnly,
                listen_addr: SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
                enable_upnp_port_forwarding: s.torrent_upnp,
                ..Default::default()
            }),
            ratelimits: LimitsConfig { upload_bps: bps(s.torrent_up_limit), download_bps: bps(s.speed_limit) },
            runtime_worker_threads: Some(16),
            // The engine stops at 128 peers by default: more of them means more fast ones among them.
            peer_limit: Some(s.torrent_peers as usize),
            ..Default::default()
        };
        let mut res = Session::new_with_opts(out.clone(), opts(s.torrent_port)).await;
        if res.is_err() && s.torrent_port != 0 {
            // The port is taken (another torrent program?): any free port will do.
            res = Session::new_with_opts(out.clone(), opts(0)).await;
        }
        if res.is_err() {
            // A damaged session file must not lock torrents out: keep it aside and start afresh
            // (the torrents are added again from the list; their files are checked once).
            let bad = dir.join(format!("session.broken-{}", now() as u64));
            if std::fs::rename(session_dir(), &bad).is_ok() {
                let _ = std::fs::remove_file(dir.join("dht.json"));
                res = Session::new_with_opts(out, opts(0)).await;
            }
        }
        let session = res.map_err(|e| format!("Torrent motoru başlatılamadı: {}", err(e)))?;
        *self.torrents.state.lock().unwrap() = EngineState {
            running: true,
            port: session.listen_addr().map(|a| a.port()),
            dht: session.get_dht().is_some(),
            upnp: s.torrent_upnp,
            error: String::new(),
        };
        Ok(session)
    }

    async fn session(self: &Arc<Self>) -> Result<Arc<Session>, String> {
        if let Some(s) = self.torrents.current() { return Ok(s); }
        let mut g = self.torrents.session.lock().await;
        if let Some(s) = g.as_ref() { return Ok(s.clone()); }
        if self.torrents.closing.load(Relaxed) { return Err("Kapanıyor".into()); }
        let s = match self.create_session().await {
            Ok(s) => s,
            Err(e) => {
                let mut st = self.torrents.state.lock().unwrap();
                st.running = false;
                st.error = e.clone();
                return Err(e);
            }
        };
        *g = Some(s.clone());
        *self.torrents.current.lock().unwrap() = Some(s.clone());
        drop(g);
        self.torrents.spawn(self.clone().reconcile());
        Ok(s)
    }

    /// Brings the (new) session in line with the list: running torrents start, paused ones stay paused,
    /// and torrents the list no longer has leave the session.
    fn reconcile(self: Arc<Self>) -> BoxFuture<'static, ()> {
        async move {
            let Some(session) = self.torrents.current() else { return };
            let items: Vec<(String, String, String)> = self.items.lock().unwrap().values()
                .filter_map(|i| i.torrent.as_ref().filter(|_| i.kind == "torrent").map(|t| (i.id.clone(), t.info_hash.clone(), i.status.clone())))
                .collect();
            let known: HashSet<String> = items.iter().map(|(_, h, _)| h.clone()).filter(|h| !h.is_empty()).collect();
            for (id, hash, status) in items {
                if is_active(&status) {
                    self.torrent_start(&id);
                    continue;
                }
                let h = Id20::from_str(&hash).ok().and_then(|h| session.get(TorrentIdOrHash::Hash(h)));
                if let Some(h) = h {
                    if !h.is_paused() { let _ = session.pause(&h).await; }
                    self.torrents.runs.lock().unwrap().entry(id).or_default().handle = Some(h);
                }
            }
            let orphans: Vec<usize> = session.with_torrents(|it| {
                it.filter(|(_, t)| !known.contains(&t.info_hash().as_string())).map(|(id, _)| id).collect()
            });
            for id in orphans { let _ = session.delete(TorrentIdOrHash::Id(id), false).await; }
        }
        .boxed()
    }

    /// Cancels everything that runs on the current session (before it is replaced or stopped).
    fn drop_runtime(&self) {
        let mut runs = self.torrents.runs.lock().unwrap();
        for r in runs.values_mut() {
            if let Some((_, t)) = r.task.take() { t.cancel(); }
            r.handle = None;
            r.seq = None;
            r.last_up = 0;
        }
        for (_, (_, t)) in self.torrents.inflight.lock().unwrap().drain() { t.cancel(); }
    }

    /// Settings saved: speed limits apply at once, network settings restart the engine.
    pub(crate) fn torrent_settings_changed(self: &Arc<Self>, b: &Settings, a: &Settings) {
        let Some(s) = self.torrents.current() else { return };
        s.ratelimits.set_upload_bps(bps(a.torrent_up_limit));
        s.ratelimits.set_download_bps(bps(a.speed_limit));
        if (b.torrent_port, b.torrent_dht, b.torrent_upnp, b.torrent_peers) == (a.torrent_port, a.torrent_dht, a.torrent_upnp, a.torrent_peers) { return; }
        let me = self.clone();
        self.torrents.spawn(async move {
            let mut g = me.torrents.session.lock().await;
            let Some(old) = g.take() else { return };
            *me.torrents.current.lock().unwrap() = None;
            me.drop_runtime();
            old.stop().await;
            drop(old);
            tokio::time::sleep(Duration::from_millis(300)).await;
            match me.create_session().await {
                Ok(s) => {
                    *g = Some(s.clone());
                    *me.torrents.current.lock().unwrap() = Some(s);
                }
                Err(e) => {
                    let mut st = me.torrents.state.lock().unwrap();
                    st.running = false;
                    st.error = e;
                }
            }
            drop(g);
            me.clone().reconcile().await;
        });
    }

    /// Quit: the session stops without marking the torrents paused, so they continue on the next start.
    pub(crate) fn torrent_shutdown(&self) {
        self.torrents.closing.store(true, Relaxed);
        let s = self.torrents.current.lock().unwrap().take();
        if let Some(s) = s {
            self.drop_runtime();
            let _ = self.torrents.rt.block_on(async { tokio::time::timeout(Duration::from_secs(3), s.stop()).await });
        }
    }

    // ----- metadata -----

    fn fetch_shared(self: &Arc<Self>, src: Src) -> MetaFut {
        let key = src.key();
        let mut map = self.torrents.inflight.lock().unwrap();
        if let Some((f, _)) = map.get(&key) { return f.clone(); }
        let token = CancellationToken::new();
        let (me, k, tk) = (self.clone(), key.clone(), token.clone());
        let task = self.torrents.rt.spawn(async move {
            let r = tokio::select! {
                _ = tk.cancelled() => Err("Durduruldu".to_owned()),
                r = me.fetch(src) => r,
            };
            if let Ok(f) = &r {
                if let Ok(m) = parse_meta(&f.bytes) {
                    let _ = std::fs::create_dir_all(torrent_dir());
                    let _ = std::fs::write(meta_path(&m.hash), &f.bytes);
                }
            }
            me.torrents.inflight.lock().unwrap().remove(&k);
            r.map(Arc::new)
        });
        let fut = task.map(|r| r.unwrap_or_else(|e| Err(e.to_string()))).boxed().shared();
        map.insert(key, (fut.clone(), token));
        fut
    }

    fn fetch(self: &Arc<Self>, src: Src) -> BoxFuture<'static, Result<Fetched, String>> {
        let me = self.clone();
        async move {
            match src {
                Src::Magnet { link, .. } => {
                    let session = me.session().await?;
                    let opts = AddTorrentOptions { list_only: true, ..Default::default() };
                    let r = session.add_torrent(AddTorrent::from_url(link), Some(opts)).await.map_err(err)?;
                    match r {
                        AddTorrentResponse::ListOnly(l) => Ok(Fetched { bytes: l.torrent_bytes.to_vec(), peers: l.seen_peers }),
                        AddTorrentResponse::AlreadyManaged(_, h) | AddTorrentResponse::Added(_, h) => {
                            let bytes = h.with_metadata(|m| m.torrent_bytes.to_vec()).map_err(err)?;
                            Ok(Fetched { bytes, peers: Vec::new() })
                        }
                    }
                }
                Src::Url { url, headers } => {
                    let mut rb = me.client.get(&url).timeout(Duration::from_secs(60));
                    for (k, v) in &headers { rb = rb.header(k.as_str(), v.as_str()); }
                    let r = rb.send().await.map_err(|e| format!("Torrent dosyası indirilemedi: {}", err(e)))?;
                    if !r.status().is_success() { return Err(format!("Torrent dosyası indirilemedi: HTTP {}", r.status())); }
                    if r.content_length().is_some_and(|n| n as usize > MAX_TORRENT_FILE) { return Err("Torrent dosyası çok büyük".into()); }
                    let b = r.bytes().await.map_err(err)?;
                    if b.len() > MAX_TORRENT_FILE { return Err("Torrent dosyası çok büyük".into()); }
                    parse_meta(&b).map_err(|_| "Bu adres bir torrent dosyası döndürmedi".to_owned())?;
                    Ok(Fetched { bytes: b.to_vec(), peers: Vec::new() })
                }
            }
        }
        .boxed()
    }

    /// Stops a metadata lookup made for this item (nobody else can be waiting for the same torrent).
    fn cancel_fetch(&self, it: &Item) {
        let key = match it.torrent.as_ref().map(|t| t.info_hash.clone()).filter(|h| !h.is_empty()) {
            Some(h) => h,
            None => it.url.clone(),
        };
        if let Some((_, t)) = self.torrents.inflight.lock().unwrap().remove(&key) { t.cancel(); }
    }

    /// Fills an item from its metadata. Fails if another list item already has this torrent.
    fn apply_meta(&self, id: &str, m: &Meta) -> Result<(), String> {
        let mut items = self.items.lock().unwrap();
        let dup = items.values().any(|i| i.id != id && i.kind == "torrent"
            && i.torrent.as_ref().is_some_and(|t| t.info_hash == m.hash));
        if dup { return Err("Bu torrent zaten listede".into()); }
        let s = self.settings();
        let it = items.get_mut(id).ok_or("İndirme bulunamadı")?;
        let t = it.torrent.get_or_insert_with(Default::default);
        t.info_hash = m.hash.clone();
        t.private = m.private;
        t.pieces = m.pieces;
        if let Some(o) = &t.only_files {
            let valid: Vec<usize> = o.iter().copied().filter(|i| m.files.iter().any(|f| f.index == *i)).collect();
            t.only_files = (!valid.is_empty()).then_some(valid);
        }
        if !t.metadata || t.files.len() != m.files.len() {
            let old: HashMap<usize, u64> = t.files.iter().map(|f| (f.index, f.done)).collect();
            t.files = m.files.iter().map(|f| TFile { done: old.get(&f.index).copied().unwrap_or(0), ..f.clone() }).collect();
        }
        t.metadata = true;
        if t.trackers.is_empty() { t.trackers = all_trackers(&m.trackers, &t.added_trackers, m.private, &s); }
        select_files(it);
        if it.path.is_empty() { it.file_name = safe_name(&m.name); }
        Ok(())
    }

    /// The item's .torrent: from disk, else from its link (magnet peers or a web address).
    async fn item_meta(self: &Arc<Self>, id: &str) -> Result<Arc<Fetched>, String> {
        let it = self.get(id).ok_or("İndirme bulunamadı")?;
        let t = it.torrent.clone().unwrap_or_default();
        if let Some((bytes, m)) = read_meta(&t.info_hash) {
            if !t.metadata { self.apply_meta(id, &m)?; }
            return Ok(Arc::new(Fetched { bytes, peers: Vec::new() }));
        }
        let src = if !t.info_hash.is_empty() {
            let s = self.settings();
            let trackers = all_trackers(&[], &t.added_trackers, false, &s);
            Src::Magnet { hash: t.info_hash.clone(), link: magnet_with_trackers(&t.info_hash, &trackers) }
        } else if is_http(&it.url) {
            Src::Url { url: it.url.clone(), headers: it.headers.clone() }
        } else {
            return Err("Torrent kaynağı bulunamadı".into());
        };
        let f = self.fetch_shared(src).await?;
        let m = parse_meta(&f.bytes)?;
        self.apply_meta(id, &m)?;
        self.save();
        Ok(f)
    }

    // ----- API -----

    /// POST /api/torrentadd
    pub async fn torrent_add(self: &Arc<Self>, b: &Value) -> Result<String, String> {
        let st = |k: &str| b[k].as_str().unwrap_or("").trim().to_owned();
        let (source, b64, folder, referer) = (st("source"), st("fileB64"), st("folder"), st("referer"));
        let ask = b["ask"].as_bool() == Some(true);
        let paused = b["paused"].as_bool() == Some(true);
        let mut t = TorrentInfo { only_files: idx_list(&b["onlyFiles"]).filter(|v| !v.is_empty()), ..Default::default() };
        for tr in str_list(&b["trackers"]) { if tracker_ok(&tr) { push_unique(&mut t.added_trackers, &tr); } }
        let (mut name, mut url, mut meta) = (String::new(), String::new(), None);
        if !b64.is_empty() {
            let bytes = decode_b64(&b64)?;
            let m = parse_meta(&bytes)?;
            t.info_hash = m.hash.clone();
            meta = Some((bytes, m));
        } else if source.to_ascii_lowercase().starts_with("magnet:") || (source.len() == 40 && source.chars().all(|c| c.is_ascii_hexdigit())) {
            let (hash, dn, trs) = hash_of_magnet(&source)?;
            for tr in trs { if tracker_ok(&tr) { push_unique(&mut t.added_trackers, &tr); } }
            name = dn.unwrap_or_default();
            url = if source.len() == 40 { format!("magnet:?xt=urn:btih:{hash}") } else { source.clone() };
            t.info_hash = hash;
        } else if is_http(&source) {
            // A .torrent link is fetched right away (it is small): the list then shows the real name and
            // files, and a torrent that is already in the list is recognised.
            reqwest::Url::parse(&source).map_err(|_| "Geçersiz adres".to_owned())?;
            url = source.clone();
            let mut headers = HashMap::new();
            headers.insert("User-Agent".to_owned(), DEFAULT_UA.to_owned());
            if !referer.is_empty() { headers.insert("Referer".to_owned(), referer.clone()); }
            if !st("cookies").is_empty() { headers.insert("Cookie".to_owned(), st("cookies")); }
            let f = tokio::time::timeout(Duration::from_secs(45), self.fetch_shared(Src::Url { url: source.clone(), headers })).await
                .map_err(|_| "Torrent dosyası 45 saniye içinde indirilemedi".to_owned())??;
            let m = parse_meta(&f.bytes)?;
            t.info_hash = m.hash.clone();
            meta = Some((f.bytes.clone(), m));
        } else {
            return Err("Bir magnet bağlantısı, .torrent adresi ya da .torrent dosyası gerekli".into());
        }
        if let Some((_, m)) = &meta { name = m.name.clone(); }

        // Already in the list: hand back that item (with any new trackers).
        if !t.info_hash.is_empty() {
            let existing = self.items.lock().unwrap().values()
                .find(|i| i.kind == "torrent" && i.torrent.as_ref().is_some_and(|x| x.info_hash == t.info_hash)).map(|i| i.id.clone());
            if let Some(id) = existing {
                // Same torrent again: merge its trackers (never into a private torrent).
                let private = self.get(&id).and_then(|i| i.torrent).is_some_and(|x| x.private);
                if !private && !t.added_trackers.is_empty() { let _ = self.add_trackers(&id, &t.added_trackers).await; }
                return Ok(id);
            }
        }

        let id = self.new_id();
        let mut headers = HashMap::new();
        headers.insert("User-Agent".to_owned(), DEFAULT_UA.to_owned());
        if !referer.is_empty() { headers.insert("Referer".to_owned(), referer.clone()); }
        let cookies = st("cookies");
        if !cookies.is_empty() { headers.insert("Cookie".to_owned(), cookies); }
        let f = Path::new(&folder);
        let folder_ok = f.is_absolute() && (f.is_dir() || f.parent().is_some_and(Path::is_dir));
        let display = if !name.trim().is_empty() { name } else if !t.info_hash.is_empty() { t.info_hash.clone() } else { "torrent".into() };
        let it = Item {
            id: id.clone(),
            kind: "torrent".into(),
            url,
            file_name: safe_name(&display),
            status: if ask { "confirm" } else if paused { "paused" } else { "queued" }.into(),
            added: now(),
            last_try: now(),
            parent_page: referer.clone(),
            referer,
            headers,
            folder: if folder_ok { folder } else { String::new() },
            torrent: Some(t),
            ..Default::default()
        };
        self.items.lock().unwrap().insert(id.clone(), it);
        if let Some((bytes, m)) = meta {
            let _ = std::fs::create_dir_all(torrent_dir());
            let _ = std::fs::write(meta_path(&m.hash), &bytes);
            if let Err(e) = self.apply_meta(&id, &m) { self.items.lock().unwrap().remove(&id); return Err(e); }
        }
        self.save();
        if !ask && !paused {
            self.torrent_start(&id);
        } else if ask {
            // Look the files up now, so the confirmation dialog (or the list) shows them without waiting.
            let (me, id2) = (self.clone(), id.clone());
            self.torrents.spawn(async move {
                if let Err(e) = me.item_meta(&id2).await {
                    if e == "Bu torrent zaten listede" {
                        me.with(&id2, |it| { it.status = "error".into(); it.error = e; });
                        me.save();
                    }
                }
            });
        }
        Ok(id)
    }

    /// POST /api/torrentinfo
    pub async fn torrent_info(self: &Arc<Self>, b: &Value) -> Result<Value, String> {
        let st = |k: &str| b[k].as_str().unwrap_or("").trim().to_owned();
        let s = self.settings();
        let (bytes, added) = if !st("id").is_empty() {
            let id = st("id");
            let f = tokio::time::timeout(META_WAIT, self.item_meta(&id)).await.map_err(|_| META_TIMEOUT_MSG.to_owned())??;
            let added = self.get(&id).and_then(|i| i.torrent).map(|t| t.added_trackers).unwrap_or_default();
            (f.bytes.clone(), added)
        } else if !st("fileB64").is_empty() {
            (decode_b64(&st("fileB64"))?, Vec::new())
        } else {
            let source = st("source");
            let (src, added) = if source.to_ascii_lowercase().starts_with("magnet:") {
                let (hash, _, trs) = hash_of_magnet(&source)?;
                if let Some((bytes, _)) = read_meta(&hash) {
                    return Ok(info_json(&parse_meta(&bytes)?, &trs, &s));
                }
                let all = all_trackers(&[], &trs, false, &s);
                (Src::Magnet { link: magnet_with_trackers(&hash, &all), hash }, trs)
            } else if is_http(&source) {
                let mut headers = HashMap::new();
                headers.insert("User-Agent".to_owned(), DEFAULT_UA.to_owned());
                if !st("referer").is_empty() { headers.insert("Referer".to_owned(), st("referer")); }
                if !st("cookies").is_empty() { headers.insert("Cookie".to_owned(), st("cookies")); }
                (Src::Url { url: source, headers }, Vec::new())
            } else {
                return Err("Bir magnet bağlantısı, .torrent adresi ya da .torrent dosyası gerekli".into());
            };
            let key = src.key();
            match tokio::time::timeout(META_WAIT, self.fetch_shared(src)).await {
                Ok(r) => (r?.bytes.clone(), added),
                Err(_) => {
                    // Nobody adds it: stop looking.
                    let used = self.items.lock().unwrap().values().any(|i| i.torrent.as_ref().is_some_and(|t| t.info_hash == key));
                    if !used { if let Some((_, t)) = self.torrents.inflight.lock().unwrap().remove(&key) { t.cancel(); } }
                    return Err("Torrent bilgisi 60 saniye içinde alınamadı (eş bulunamadı)".into());
                }
            }
        };
        Ok(info_json(&parse_meta(&bytes)?, &added, &s))
    }

    /// POST /api/torrentconfirm
    pub fn torrent_confirm(self: &Arc<Self>, b: &Value) -> Result<(), String> {
        let id = b["id"].as_str().unwrap_or("").to_owned();
        let folder = b["folder"].as_str().unwrap_or("").trim().to_owned();
        let only = idx_list(&b["onlyFiles"]);
        if only.as_ref().is_some_and(|v| v.is_empty()) { return Err("En az bir dosya seçin".into()); }
        let trackers: Vec<String> = str_list(&b["trackers"]).into_iter().filter(|t| tracker_ok(t)).collect();
        let r = self.with(&id, |it| -> Result<bool, String> {
            if it.kind != "torrent" { return Err("Bu bir torrent değil".into()); }
            if it.status != "confirm" { return Ok(false); }
            let f = Path::new(&folder);
            if f.is_absolute() && (f.is_dir() || f.parent().is_some_and(Path::is_dir)) { it.folder = folder.clone(); }
            let t = it.torrent.get_or_insert_with(Default::default);
            if let Some(o) = only {
                if t.metadata && o.iter().any(|i| !t.files.iter().any(|f| f.index == *i)) { return Err("Geçersiz dosya numarası".into()); }
                t.only_files = Some(o);
            }
            for tr in &trackers { push_unique(&mut t.added_trackers, tr); }
            if !trackers.is_empty() { t.trackers.clear(); }
            select_files(it);
            it.status = "paused".into();
            Ok(true)
        }).ok_or("İndirme bulunamadı")??;
        if r && b["start"].as_bool() == Some(true) { self.torrent_start(&id); } else { self.save(); }
        Ok(())
    }

    /// POST /api/torrentfiles
    pub async fn torrent_files(self: &Arc<Self>, b: &Value) -> Result<(), String> {
        let id = b["id"].as_str().unwrap_or("").to_owned();
        let only = idx_list(&b["onlyFiles"]).ok_or("onlyFiles gerekli")?;
        if only.is_empty() { return Err("En az bir dosya seçin".into()); }
        let it = self.get(&id).filter(|i| i.kind == "torrent").ok_or("Torrent bulunamadı")?;
        let t = it.torrent.clone().unwrap_or_default();
        if t.metadata && only.iter().any(|i| !t.files.iter().any(|f| f.index == *i)) { return Err("Geçersiz dosya numarası".into()); }
        if let (Some(h), Some(s)) = (self.torrents.handle(&id), self.torrents.current()) {
            if matches!(h.stats().state, TorrentStatsState::Initializing { .. }) {
                return Err("Torrent dosyaları denetleniyor; biraz sonra yeniden deneyin".into());
            }
            let set: HashSet<usize> = only.iter().copied().collect();
            s.update_only_files(&h, &set).await.map_err(err)?;
        }
        let more = self.with(&id, |it| {
            let t = it.torrent.get_or_insert_with(Default::default);
            t.only_files = Some(only.clone());
            t.marked = false;
            select_files(it);
            let t = it.torrent.as_ref().unwrap();
            t.files.iter().any(|f| f.selected && f.done < f.size)
        }).unwrap_or(false);
        // A finished torrent with newly chosen files goes back to downloading, and stops again when those are
        // done: only resuming a finished torrent by hand means "share it".
        if more && matches!(it.status.as_str(), "complete" | "seeding") {
            self.with(&id, |it| {
                if let Some(t) = it.torrent.as_mut() { t.seed_forever = false; }
                if it.status == "complete" { it.status = "paused".into(); }
            });
        }
        self.save();
        if more && it.status == "complete" { self.torrent_start(&id); }
        Ok(())
    }

    /// POST /api/torrenttrackers
    pub async fn torrent_trackers(self: &Arc<Self>, b: &Value) -> Result<(), String> {
        let id = b["id"].as_str().unwrap_or("").to_owned();
        let add = str_list(&b["add"]);
        if let Some(bad) = add.iter().find(|t| !tracker_ok(t)) {
            return Err(format!("Desteklenmeyen tracker adresi: {bad} (udp://, http:// ve https:// desteklenir)"));
        }
        if add.is_empty() { return Err("Eklenecek tracker yok".into()); }
        if self.get(&id).filter(|i| i.kind == "torrent").is_none() { return Err("Torrent bulunamadı".into()); }
        self.add_trackers(&id, &add).await
    }

    async fn add_trackers(self: &Arc<Self>, id: &str, add: &[String]) -> Result<(), String> {
        let s = self.settings();
        let new = self.with(id, |it| {
            let t = it.torrent.get_or_insert_with(Default::default);
            let mut n = 0;
            for tr in add { if tracker_ok(tr) && push_unique(&mut t.added_trackers, tr) { n += 1; } }
            for tr in add { if tracker_ok(tr) { push_unique(&mut t.trackers, tr); } }
            let own: Vec<String> = t.trackers.clone();
            t.trackers = all_trackers(&own, &t.added_trackers, t.private, &s);
            n
        }).unwrap_or(0);
        self.save();
        if new > 0 { self.readd(id).await?; }
        Ok(())
    }

    /// POST /api/torrentoptions
    pub fn torrent_options(self: &Arc<Self>, b: &Value) -> Result<(), String> {
        let id = b["id"].as_str().unwrap_or("").to_owned();
        let seq = b["sequential"].as_bool();
        self.with(&id, |it| {
            if let (Some(t), Some(q)) = (it.torrent.as_mut(), seq) { t.sequential = q; }
        }).ok_or("Torrent bulunamadı")?;
        if seq == Some(false) {
            if let Some(r) = self.torrents.runs.lock().unwrap().get_mut(&id) { r.seq = None; }
        }
        self.save();
        Ok(())
    }

    /// A torrent's trackers are part of how it was added to the session, so new ones mean adding it
    /// again. The verified-pieces file is kept across that, so nothing is checked again.
    async fn readd(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let h = self.torrents.runs.lock().unwrap().get_mut(id).and_then(|r| { r.seq = None; r.handle.take() });
        let (Some(h), Some(s)) = (h, self.torrents.current()) else { return Ok(()) };
        if !h.is_paused() { let _ = s.pause(&h).await; }
        let hash = format!("{:?}", h.info_hash());
        let bitv = session_dir().join(format!("{hash}.bitv"));
        let keep = session_dir().join(format!("{hash}.bitv.keep"));
        let kept = std::fs::copy(&bitv, &keep).is_ok();
        let r = s.delete(TorrentIdOrHash::Id(h.id()), false).await;
        if kept { let _ = std::fs::rename(&keep, &bitv); }
        r.map_err(err)?;
        if self.get(id).is_some_and(|i| is_active(&i.status)) {
            self.with(id, |it| it.status = "paused".into());
            self.torrent_start(id);
        }
        Ok(())
    }

    // ----- start / stop / remove -----

    pub(crate) fn torrent_start(self: &Arc<Self>, id: &str) {
        if self.torrents.closing.load(Relaxed) { return; }
        let gen = self.torrents.gen.fetch_add(1, Relaxed);
        let token = CancellationToken::new();
        {
            let mut runs = self.torrents.runs.lock().unwrap();
            let r = runs.entry(id.to_owned()).or_default();
            if r.task.is_some() { return; }
            r.task = Some((gen, token.clone()));
        }
        let ok = self.with(id, |it| {
            if let Some(t) = it.torrent.as_mut() { if it.status == "complete" { t.seed_forever = true; } }
            it.status = "starting".into();
            it.error.clear();
            it.last_try = now();
        });
        if ok.is_none() {
            self.torrents.runs.lock().unwrap().remove(id);
            return;
        }
        let (me, id) = (self.clone(), id.to_owned());
        self.torrents.spawn(async move {
            let res = tokio::select! {
                _ = token.cancelled() => None,
                r = me.clone().start_inner(id.clone()) => Some(r),
            };
            if let Some(r) = me.torrents.runs.lock().unwrap().get_mut(&id) {
                if r.task.as_ref().is_some_and(|(g, _)| *g == gen) { r.task = None; }
            }
            if let Some(Err(e)) = res {
                me.with(&id, |it| {
                    if is_active(&it.status) {
                        it.status = "error".into();
                        it.error = e;
                        it.speed = 0;
                    }
                });
            }
            me.save();
        });
    }

    fn start_inner(self: Arc<Self>, id: String) -> BoxFuture<'static, Result<(), String>> {
        async move {
            let session = self.session().await?;
            let it = self.get(&id).ok_or("İndirme bulunamadı")?;
            let t = it.torrent.clone().unwrap_or_default();
            // Already in the session (paused, or brought back by the session store)?
            let existing = self.torrents.handle(&id).or_else(|| {
                Id20::from_str(&t.info_hash).ok().and_then(|h| session.get(TorrentIdOrHash::Hash(h)))
            });
            if let Some(h) = existing {
                let errored = matches!(h.stats().state, TorrentStatsState::Error);
                if h.is_paused() || errored { session.unpause(&h).await.map_err(err)?; }
                if let Some(r) = self.torrents.runs.lock().unwrap().get_mut(&id) { r.handle = Some(h); }
                return Ok(());
            }
            let fetched = self.item_meta(&id).await?;
            let meta = parse_meta(&fetched.bytes)?;
            let it = self.get(&id).ok_or("İndirme bulunamadı")?;
            let t = it.torrent.clone().unwrap_or_default();
            let s = self.settings();
            // Where the files go: decided once, on the first start.
            let (out_dir, path, own) = if !t.out_dir.is_empty() && !it.path.is_empty() {
                (PathBuf::from(&t.out_dir), it.path.clone(), t.own_dir)
            } else {
                let save = s.torrent_target(&it.folder);
                if meta.multi {
                    let dir = unique_path(&save, &safe_name(&meta.name));
                    (dir.clone(), dir.to_string_lossy().into_owned(), true)
                } else {
                    let fname = meta.files.first().map(|f| f.name.clone()).unwrap_or_else(|| meta.name.clone());
                    let p = save.join(&fname);
                    if p.exists() {
                        // Never write over a file that is already there.
                        let stem = fname.rsplit_once('.').map(|(a, _)| a).filter(|a| !a.is_empty()).unwrap_or(&fname);
                        let dir = unique_path(&save, &safe_name(stem));
                        (dir.clone(), dir.join(&fname).to_string_lossy().into_owned(), true)
                    } else {
                        (save, p.to_string_lossy().into_owned(), false)
                    }
                }
            };
            std::fs::create_dir_all(&out_dir).map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;
            let trackers = all_trackers(&meta.trackers, &t.added_trackers, meta.private, &s);
            let opts = AddTorrentOptions {
                only_files: t.only_files.clone().filter(|v| !v.is_empty()),
                overwrite: true,
                output_folder: Some(out_dir.to_string_lossy().into_owned()),
                initial_peers: (!fetched.peers.is_empty()).then(|| fetched.peers.clone()),
                ..Default::default()
            };
            let bytes = build_torrent(&meta.info_bytes, &trackers);
            let resp = session.add_torrent(AddTorrent::from_bytes(bytes), Some(opts)).await.map_err(err)?;
            let h = resp.into_handle().ok_or("Torrent eklenemedi")?;
            if h.is_paused() { session.unpause(&h).await.map_err(err)?; }
            self.with(&id, |it| {
                it.path = path;
                let t = it.torrent.get_or_insert_with(Default::default);
                t.out_dir = out_dir.to_string_lossy().into_owned();
                t.own_dir = own;
                t.trackers = trackers;
            });
            match self.torrents.runs.lock().unwrap().get_mut(&id) {
                Some(r) => r.handle = Some(h),
                None => return Err("Durduruldu".into()),
            }
            self.save();
            Ok(())
        }
        .boxed()
    }

    pub(crate) fn torrent_stop(self: &Arc<Self>, id: &str) {
        let (task, h) = match self.torrents.runs.lock().unwrap().get_mut(id) {
            Some(r) => { r.seq = None; (r.task.take(), r.handle.clone()) }
            None => (None, None),
        };
        if let Some((_, t)) = task { t.cancel(); }
        if let Some(it) = self.get(id) { self.cancel_fetch(&it); }
        let finished = h.as_ref().is_some_and(|h| h.stats().finished);
        self.with(id, |it| {
            if is_active(&it.status) { it.status = if finished { "complete" } else { "paused" }.into(); }
            it.speed = 0;
            it.eta = None;
            if let Some(t) = it.torrent.as_mut() { t.seed_forever = false; t.up_speed = 0; t.peers = 0; t.seeds = 0; }
        });
        if let (Some(h), Some(s)) = (h, self.torrents.current()) {
            self.torrents.spawn(async move { if !h.is_paused() { let _ = s.pause(&h).await; } });
        }
        self.save();
    }

    pub(crate) async fn torrent_remove(self: &Arc<Self>, id: &str, delete_files: bool) {
        let run = self.torrents.runs.lock().unwrap().remove(id);
        if let Some((_, t)) = run.as_ref().and_then(|r| r.task.as_ref()) { t.cancel(); }
        let Some(it) = self.get(id) else { return };
        self.cancel_fetch(&it);
        let t = it.torrent.clone().unwrap_or_default();
        let handle = run.and_then(|r| r.handle).or_else(|| {
            let s = self.torrents.current()?;
            Id20::from_str(&t.info_hash).ok().and_then(|h| s.get(TorrentIdOrHash::Hash(h)))
        });
        // The files, relative to the output folder: from the engine, else from the saved .torrent.
        let mut files: Vec<PathBuf> = handle.as_ref()
            .and_then(|h| h.with_metadata(|m| m.file_infos.iter().map(|f| f.relative_filename.clone()).collect()).ok())
            .unwrap_or_default();
        if files.is_empty() {
            if let Some((_, m)) = read_meta(&t.info_hash) {
                files = m.files.iter().map(|f| f.name.split('/').collect::<PathBuf>()).collect();
                if !m.multi { files = vec![PathBuf::from(&m.name)]; }
            }
        }
        if let (Some(h), Some(s)) = (handle, self.torrents.current()) {
            let _ = s.delete(TorrentIdOrHash::Id(h.id()), false).await;
        }
        self.items.lock().unwrap().remove(id);
        self.save();
        if delete_files && !t.out_dir.is_empty() {
            let out = PathBuf::from(&t.out_dir);
            let mut dirs: HashSet<PathBuf> = HashSet::new();
            for f in &files {
                let _ = std::fs::remove_file(out.join(f));
                let mut p = f.parent();
                while let Some(d) = p.filter(|d| !d.as_os_str().is_empty()) {
                    dirs.insert(out.join(d));
                    p = d.parent();
                }
            }
            let mut dirs: Vec<PathBuf> = dirs.into_iter().collect();
            dirs.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
            for d in dirs { let _ = std::fs::remove_dir(d); } // only succeeds when empty
            if t.own_dir { let _ = std::fs::remove_dir(&out); }
        }
        if !t.info_hash.is_empty() {
            let _ = std::fs::remove_file(meta_path(&t.info_hash));
            let _ = std::fs::remove_file(session_dir().join(format!("{}.bitv", t.info_hash)));
        }
    }

    // ----- status -----

    fn poll_loop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        async move {
            let mut last_save = Instant::now();
            let mut dirty = false;
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if self.torrents.closing.load(Relaxed) { continue; }
                let Some(session) = self.torrents.current() else { continue };
                let api = Api::new(session.clone(), None);
                let handles: Vec<(String, Arc<ManagedTorrent>)> = self.torrents.runs.lock().unwrap().iter()
                    .filter_map(|(id, r)| r.handle.clone().map(|h| (id.clone(), h))).collect();
                let ratio = self.settings().seed_ratio;
                for (id, h) in handles {
                    dirty |= self.poll_one(&session, &api, &id, &h, ratio).await;
                }
                if dirty && last_save.elapsed() >= Duration::from_secs(5) {
                    self.save();
                    dirty = false;
                    last_save = Instant::now();
                }
            }
        }
        .boxed()
    }

    /// Copies one torrent's engine state into its item. Returns whether it is running.
    async fn poll_one(self: &Arc<Self>, session: &Arc<Session>, api: &Api, id: &str, h: &Arc<ManagedTorrent>, ratio_limit: f64) -> bool {
        let st = h.stats();
        let haves = api.api_dump_haves(TorrentIdOrHash::Id(h.id())).ok();
        let live = matches!(st.state, TorrentStatsState::Live);
        let delta = {
            let mut runs = self.torrents.runs.lock().unwrap();
            let Some(r) = runs.get_mut(id) else { return false };
            if live {
                let d = st.uploaded_bytes.checked_sub(r.last_up).unwrap_or(st.uploaded_bytes);
                r.last_up = st.uploaded_bytes;
                d
            } else {
                r.last_up = 0;
                0
            }
        };
        let engine = match st.state {
            TorrentStatsState::Initializing { .. } => "starting",
            TorrentStatsState::Live => if st.finished { "seeding" } else { "downloading" },
            TorrentStatsState::Paused => if st.finished { "complete" } else { "paused" },
            TorrentStatsState::Error => "error",
        };
        let trackers: Vec<String> = {
            let mut v: Vec<String> = h.shared().trackers.iter().map(|u| u.to_string()).collect();
            v.sort();
            v
        };
        let (mut active, mut stop_seeding, mut mark) = (false, false, None);
        self.with(id, |it| {
            if self.torrents.closing.load(Relaxed) { return; }
            let url = it.url.clone();
            let referer = it.referer.clone();
            let t = it.torrent.get_or_insert_with(Default::default);
            t.uploaded += delta;
            match st.live.as_ref() {
                Some(l) => {
                    it.speed = l.download_speed.as_bytes();
                    t.up_speed = l.upload_speed.as_bytes();
                    t.peers = l.snapshot.peer_stats.live;
                    t.seeds = l.snapshot.peer_stats.live_seeders;
                }
                None => { it.speed = 0; t.up_speed = 0; t.peers = 0; t.seeds = 0; }
            }
            if matches!(st.state, TorrentStatsState::Live | TorrentStatsState::Paused) {
                for (i, done) in st.file_progress.iter().enumerate() {
                    if let Some(f) = t.files.iter_mut().find(|f| f.index == i) { f.done = (*done).min(f.size); }
                }
                // Counted per file: the engine counts whole pieces, which run over into unselected files.
                let sel = t.files.iter().filter(|f| f.selected);
                (it.size, it.downloaded) = sel.fold((0, 0), |(s, d), f| (s + f.size, d + f.done));
            }
            if let Some((bf, n)) = haves.as_ref() {
                t.pieces = *n;
                t.pieces_have = bf.count_ones() as u32;
            }
            if !trackers.is_empty() { t.trackers = trackers; }
            t.ratio = if it.downloaded > 0 { (t.uploaded as f64 / it.downloaded as f64 * 1000.0).round() / 1000.0 } else { 0.0 };
            it.eta = if st.finished { Some(0.0) } else if it.speed > 0 { Some(it.size.saturating_sub(it.downloaded) as f64 / it.speed as f64) } else { None };
            if !is_active(&it.status) { return; }
            active = true;
            match engine {
                "error" => {
                    it.status = "error".into();
                    it.error = st.error.clone().unwrap_or_default().chars().take(300).collect();
                }
                "starting" | "downloading" | "seeding" => it.status = engine.into(),
                _ => {} // paused in the engine while starting: the start task decides
            }
            if engine == "seeding" {
                if !t.marked {
                    t.marked = true;
                    mark = Some((url, referer, t.only_files.clone()));
                }
                let reached = ratio_limit == 0.0 || (ratio_limit > 0.0 && t.ratio >= ratio_limit);
                if reached && !t.seed_forever { stop_seeding = true; }
            }
        });
        if let Some((url, referer, only)) = mark {
            self.notify_done(id);
            // Mark of the Web on the downloaded files, as for every other download.
            let out = h.output_folder().to_path_buf();
            let files: Vec<PathBuf> = h.with_metadata(|m| m.file_infos.iter().enumerate()
                .filter(|(i, f)| !f.attrs.padding && only.as_ref().is_none_or(|o| o.contains(i)))
                .map(|(_, f)| out.join(&f.relative_filename)).collect()).unwrap_or_default();
            for f in files { mark_downloaded(&f.to_string_lossy(), &url, &referer); }
        }
        if stop_seeding {
            let _ = session.pause(h).await;
            self.with(id, |it| {
                it.status = "complete".into();
                it.speed = 0;
                if let Some(t) = it.torrent.as_mut() { t.up_speed = 0; t.peers = 0; t.seeds = 0; }
            });
            self.save();
        }
        // Sequential download: where the next missing data of the first unfinished file starts.
        let files = self.get(id).and_then(|i| i.torrent).filter(|t| t.sequential).map(|t| t.files);
        let live = h.live().map(|l| Arc::as_ptr(&l) as *const u8 as usize);
        let target = (|| {
            let (files, live, (bf, _)) = (files?, live?, haves.as_ref()?);
            let f = files.iter().filter(|f| f.selected && f.done < f.size).min_by_key(|f| f.index)?;
            let (range, offset, plen) = h.with_metadata(|m| {
                let fi = &m.file_infos[f.index];
                (fi.piece_range.clone(), fi.offset_in_torrent, m.lengths().default_piece_length() as u64)
            }).ok()?;
            let first = range.clone().find(|p| !bf.get(*p as usize).is_some_and(|b| *b))?;
            Some((live, f.index, (first as u64 * plen).saturating_sub(offset)))
        })();
        drop(haves);
        self.poll_sequential(id, h, target).await;
        active
    }

    async fn poll_sequential(&self, id: &str, h: &Arc<ManagedTorrent>, target: Option<(usize, usize, u64)>) {
        let mut cur = self.torrents.runs.lock().unwrap().get_mut(id).and_then(|r| r.seq.take());
        let Some((live, file, pos)) = target else { return };
        if cur.as_ref().is_some_and(|s| s.live != live || s.file != file) { cur = None; }
        if cur.is_none() {
            if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(3), h.clone().stream(file)).await {
                cur = Some(Seq { live, file, stream: Box::new(s) });
            }
        }
        if let Some(s) = cur.as_mut() { let _ = Pin::new(&mut *s.stream).start_seek(SeekFrom::Start(pos)); }
        if let Some(r) = self.torrents.runs.lock().unwrap().get_mut(id) { r.seq = cur; }
    }
}

/// Marks the chosen files and sets the item size to their total.
fn select_files(it: &mut Item) {
    let Some(t) = it.torrent.as_mut() else { return };
    for f in t.files.iter_mut() {
        f.selected = t.only_files.as_ref().is_none_or(|o| o.contains(&f.index));
    }
    if t.metadata { it.size = t.files.iter().filter(|f| f.selected).map(|f| f.size).sum(); }
}

fn info_json(m: &Meta, added: &[String], s: &Settings) -> Value {
    json!({
        "name": m.name,
        "infoHash": m.hash,
        "size": m.files.iter().map(|f| f.size).sum::<u64>(),
        "files": m.files.iter().map(|f| json!({ "index": f.index, "name": f.name, "size": f.size })).collect::<Vec<_>>(),
        "trackers": all_trackers(&m.trackers, added, m.private, s),
        "private": m.private,
    })
}
