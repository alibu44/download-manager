// Hands browser downloads to the Download Manager app (http://127.0.0.1:52931),
// the way IDM's browser integration takes over downloads, and keeps a per-tab list
// of the video/audio files and HLS/DASH streams each page loads.
const API = 'http://127.0.0.1:52931/api/';
const passThrough = new Set(); // URLs we deliberately let the browser download
const SMALL = 1024 * 1024; // media files below this are not listed
// Set to true by tools/paketle.ps1 for the Chrome Web Store / Edge Add-ons packages (store policy).
const NO_YOUTUBE = false;

async function getEnabled() {
  const { enabled = true } = await chrome.storage.local.get('enabled');
  return enabled;
}

async function appAlive() {
  try {
    const r = await fetch(API + 'ping', { signal: AbortSignal.timeout(800) });
    return (await r.json()).app === 'download-manager';
  } catch {
    return false;
  }
}

// Store builds and Firefox have an ID the app does not know in advance: the app asks the user
// once ("allow this browser extension?") and remembers the answer. Returns whether we are allowed.
async function paired() {
  try {
    const r = await fetch(API + 'pair', { method: 'POST', signal: AbortSignal.timeout(1500) });
    return r.ok && (await r.json()).paired === true;
  } catch {
    return false;
  }
}

async function post(path, body) {
  const r = await fetch(API + path, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
  });
  const j = await r.json().catch(() => ({}));
  if (r.status === 403) {
    await paired(); // makes the app show its pairing dialog
    throw new Error('Download Manager penceresinde bu eklentiye izin verin, sonra tekrar deneyin.');
  }
  if (!r.ok) throw new Error(j.error || `HTTP ${r.status}`);
  return j;
}

async function cookieHeader(url) {
  try {
    const cs = await chrome.cookies.getAll({ url });
    return cs.map((c) => `${c.name}=${c.value}`).join('; ');
  } catch {
    return '';
  }
}

// ask: the app shows its "download file info" dialog (name, folder, start / later / cancel) first.
async function sendToApp(url, { filename = '', referer = '', show = true, ask = false, size = 0 } = {}) {
  return post('add', {
    url, filename, referer, show, ask, size,
    cookies: await cookieHeader(url),
    userAgent: navigator.userAgent,
  });
}

const baseName = (p) => (p || '').split(/[\/]/).pop();

// Magnet links and .torrent files go to the app's torrent window (it always asks for confirmation).
const isMagnet = (u) => /^magnet:/i.test(u || '');
const isTorrentUrl = (u) => { try { return /\.torrent$/i.test(new URL(u).pathname); } catch { return false; } };
async function sendTorrent(source, referer) {
  if (!(await ready())) return { ok: false, error: 'app-offline' };
  try {
    await post('torrentadd', {
      source, referer: referer || '', ask: true,
      cookies: source.startsWith('http') ? await cookieHeader(source) : '',
    });
  } catch (e) {
    return { ok: false, error: String(e.message || e) };
  }
  try { await post('show', {}); } catch { /* the window is only a convenience */ }
  return { ok: true };
}

// App settings the extension needs (smallest download worth handing over, category folders). Cached briefly.
let appSettings = { at: 0, minCaptureKb: 1024, organize: false, categories: [] };
async function loadSettings() {
  if (Date.now() - appSettings.at > 30000) {
    try {
      const r = await fetch(API + 'settings', { signal: AbortSignal.timeout(800) });
      const j = await r.json();
      appSettings = {
        at: Date.now(), minCaptureKb: Number.isFinite(j.minCaptureKb) ? j.minCaptureKb : 1024,
        organize: j.organize === true, categories: Array.isArray(j.categories) ? j.categories : [],
      };
      chrome.storage.local.set({ appSettings });
    } catch {
      // App closed: keep sorting with the settings it had last.
      appSettings = { ...appSettings, ...(await chrome.storage.local.get('appSettings')).appSettings, at: Date.now() };
    }
  }
  return appSettings;
}
async function minCapture() { return (await loadSettings()).minCaptureKb * 1024; }

/** Where a download the browser keeps (small files, page-made files) goes: the app's category folder. */
async function sortedName(item) {
  const name = item.filename || '';
  if (!name || /[\\/]/.test(name) || !(await getEnabled())) return null; // the page or an extension chose a folder
  const { organize, categories } = await loadSettings();
  if (!organize) return null;
  const ext = /\.([^.]+)$/.exec(name)?.[1].toLowerCase() || '';
  const cat = categories.find((c) => ext && String(c.exts || '').toLowerCase().split(/[\s,;.]+/).includes(ext))
    || categories.find((c) => c.key === 'Other');
  const folder = String(cat?.folder || '').replace(/[<>:"/\\|?*\x00-\x1f]/g, '_').replace(/^[. ]+|[. ]+$/g, '');
  return folder ? `${folder}/${name}` : null;
}

// The browser's own download bubble / "Save as" window is hidden while the app takes over downloads.
async function getHideUi() {
  const { hideUi = true } = await chrome.storage.local.get('hideUi');
  return hideUi;
}
async function syncUi(ready) {
  if (!chrome.downloads.setUiOptions) return; // Firefox, old Chrome
  const hide = ready && await getHideUi();
  chrome.downloads.setUiOptions({ enabled: !hide }).catch(() => {});
}
async function ready() {
  const ok = (await getEnabled()) && (await appAlive()) && (await paired());
  syncUi(ok);
  return ok;
}
chrome.runtime.onStartup.addListener(() => { ready(); });
chrome.alarms?.create('dm-check', { periodInMinutes: 1 });
chrome.alarms?.onAlarm.addListener((a) => { if (a.name === 'dm-check') ready(); });

/** Decides whether the app takes this download; true when it was handed over. */
async function takeOver(item, totalBytes) {
  const url = item.finalUrl || item.url;
  if (!/^https?:/i.test(url) || item.byExtensionId === chrome.runtime.id) return false;
  if (passThrough.delete(url)) return false;
  if (item.state && item.state !== 'in_progress') return false; // restored history entry or already finished
  const torrent = item.mime === 'application/x-bittorrent' || /\.torrent$/i.test(baseName(item.filename))
    || isTorrentUrl(url) || isTorrentUrl(item.url);
  if (!torrent && totalBytes > 0 && totalBytes < await minCapture()) return false;
  if (!(await ready())) return false; // app closed / not allowed yet: the browser keeps its download

  try {
    await chrome.downloads.cancel(item.id);
    await chrome.downloads.erase({ id: item.id });
  } catch { return false; /* finished in the meantime: the browser already has the file */ }
  try {
    if (torrent) {
      const r = await sendTorrent(url, item.referrer || '');
      if (!r.ok) throw new Error(r.error);
    } else {
      await sendToApp(url, { filename: baseName(item.filename), referer: item.referrer || '', ask: true, size: Math.max(totalBytes, 0) });
    }
  } catch {
    // The app refused it: fall back to a normal browser download.
    passThrough.add(url);
    chrome.downloads.download({ url });
  }
  return true;
}

if (chrome.downloads.onDeterminingFilename) {
  // Chrome / Edge: this fires before the "Save as" window and the download bubble, and the browser
  // waits for suggest() — so a download the app takes is cancelled before anything shows up.
  chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
    takeOver(item, item.fileSize || item.totalBytes || 0)
      .then(async (taken) => {
        if (taken) return;
        const filename = await sortedName(item).catch(() => null);
        if (filename) suggest({ filename, conflictAction: 'uniquify' }); else suggest();
      })
      .catch(() => suggest());
    return true; // suggest() is called asynchronously
  });
} else {
  // Firefox has no such hook: take the download over as soon as it is created.
  chrome.downloads.onCreated.addListener((item) => { takeOver(item, item.totalBytes || 0); });
}

// Right-click a link -> "Download Manager ile indir"
chrome.runtime.onInstalled.addListener(() => {
  ready();
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({ id: 'dm-link', title: 'Download Manager ile indir', contexts: ['link', 'video', 'audio', 'image'] });
    chrome.contextMenus.create({
      id: 'dm-magnet', title: "Torrent olarak Download Manager'a gönder", contexts: ['link'],
      targetUrlPatterns: ['magnet:*', '*://*/*.torrent', '*://*/*.torrent?*'],
    });
  });
});
chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  const url = info.linkUrl || info.srcUrl;
  if (!url) return;
  if (isMagnet(url) || info.menuItemId === 'dm-magnet' || isTorrentUrl(url)) {
    if (isMagnet(url) || /^https?:/i.test(url)) sendTorrent(url, tab?.url || '').catch(() => {});
    return;
  }
  if (!/^https?:/i.test(url) || !(await appAlive())) return;
  sendToApp(url, { referer: tab?.url || '', ask: true }).catch(() => {});
});

/* ---------- media sniffer ---------- */
const MEDIA_EXT = /\.(mp4|mkv|webm|mov|avi|flv|m4v|mp3|m4a|flac|ogg|opus|wav|aac)$/i;
const STREAM_EXT = /\.(m3u8|mpd)$/i;
const SEGMENT = /\.(ts|m4s|cmfv|cmfa)$|(^|[\/_-])(seg|segment|frag|chunk)[-_]?\d+/i;
const MAX_PER_TAB = 30;
let chain = Promise.resolve(); // serialises storage updates from concurrent requests

const key = (tabId) => 'm' + tabId;
async function mediaFor(tabId) {
  return (await chrome.storage.session.get(key(tabId)))[key(tabId)] || [];
}
function setBadge(tabId, n) {
  chrome.action.setBadgeBackgroundColor({ tabId, color: '#2e9d3a' }).catch(() => {});
  chrome.action.setBadgeText({ tabId, text: n ? String(n) : '' }).catch(() => {});
}
function remember(tabId, entry) {
  chain = chain.then(async () => {
    const list = await mediaFor(tabId);
    if (list.some((m) => m.url === entry.url) || list.length >= MAX_PER_TAB) return;
    list.push(entry);
    await chrome.storage.session.set({ [key(tabId)]: list });
    setBadge(tabId, list.length);
  }).catch(() => {});
}

chrome.webRequest.onHeadersReceived.addListener((d) => {
  if (d.tabId < 0 || (d.statusCode !== 200 && d.statusCode !== 206)) return;
  let u;
  try { u = new URL(d.url); } catch { return; }
  if (/(^|\.)googlevideo\.com$/.test(u.hostname)) return; // YouTube: handled by the video button
  const h = Object.fromEntries((d.responseHeaders || []).map((x) => [x.name.toLowerCase(), x.value || '']));
  const type = (h['content-type'] || '').toLowerCase();
  const size = +((h['content-range'] || '').split('/')[1] || h['content-length'] || 0) || 0;
  let name = u.pathname.split('/').pop() || '';
  try { name = decodeURIComponent(name); } catch { /* keep the raw name */ }
  if (STREAM_EXT.test(u.pathname) || /mpegurl|dash\+xml/.test(type)) {
    return remember(d.tabId, { url: d.url, kind: 'stream', type: /mpd|dash/.test(type + u.pathname) ? 'DASH' : 'HLS', size: 0, name });
  }
  // Only whole files a <video>/<audio> element loads; MSE players fetch fragments via XHR instead.
  if (d.type !== 'media' || SEGMENT.test(u.pathname)) return;
  if (!/^(video|audio)\//.test(type) && !MEDIA_EXT.test(u.pathname)) return;
  if (size && size < SMALL) return;
  remember(d.tabId, { url: d.url, kind: 'file', type: type.split(';')[0] || 'media', size, name });
}, { urls: ['http://*/*', 'https://*/*'], types: ['media', 'xmlhttprequest', 'other', 'object'] }, ['responseHeaders']);

chrome.tabs.onUpdated.addListener((tabId, change) => {
  if (change.status === 'loading' && change.url) {
    chain = chain.then(() => chrome.storage.session.remove(key(tabId))).catch(() => {});
    setBadge(tabId, 0);
  }
});
chrome.tabs.onRemoved.addListener((tabId) => { chrome.storage.session.remove(key(tabId)); });

async function grab(m, tab) {
  if (m.kind === 'stream') {
    return post('add', {
      url: m.url, title: tab.title || m.name || 'video', description: `Akış (${m.type})`, referer: tab.url || '',
      format: { label: `Akış (${m.type})`, format: 'bv*+ba/b', merge: 'mp4' }, userAgent: navigator.userAgent,
    });
  }
  return sendToApp(m.url, { referer: tab.url || '', show: false });
}

// Messages from the video button and the popup.
chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  (async () => {
    try {
      if (msg.type === 'status') {
        const alive = await appAlive();
        const isPaired = alive && await paired();
        syncUi(alive && isPaired && await getEnabled());
        return reply({ ok: true, alive, enabled: await getEnabled(), paired: isPaired, hideUi: await getHideUi(), canHideUi: !!chrome.downloads.setUiOptions });
      }
      if (msg.type === 'setEnabled') { await chrome.storage.local.set({ enabled: !!msg.enabled }); ready(); return reply({ ok: true }); }
      if (msg.type === 'setHideUi') { await chrome.storage.local.set({ hideUi: !!msg.hideUi }); ready(); return reply({ ok: true }); }
      if (msg.type === 'magnet') {
        if (!(await getEnabled())) return reply({ ok: false, error: 'disabled' });
        return reply(await sendTorrent(msg.url, msg.referer));
      }
      if (msg.type === 'media') return reply({ ok: true, data: await mediaFor(msg.tabId ?? sender.tab?.id) });
      if (!(await appAlive())) return reply({ ok: false, error: 'app-offline' });
      if (msg.type === 'formats') {
        if (NO_YOUTUBE && /^https?:\/\/([^/]+\.)?(youtube\.com|youtu\.be)\//i.test(msg.url)) {
          return reply({ ok: false, error: 'Mağaza sürümü YouTube videolarını indirmez (mağaza kuralı).' });
        }
        return reply({ ok: true, data: await post('formats', { url: msg.url }) });
      }
      if (msg.type === 'addVideo') {
        return reply({ ok: true, data: await post('add', { url: msg.url, title: msg.title, description: msg.format.label, format: msg.format, referer: msg.referer || '', userAgent: navigator.userAgent }) });
      }
      if (msg.type === 'grab') return reply({ ok: true, data: await grab(msg.item, msg.tab || sender.tab || {}) });
      if (msg.type === 'show') return reply({ ok: true, data: await post('show', {}) });
      reply({ ok: false, error: 'unknown' });
    } catch (e) {
      reply({ ok: false, error: String(e.message || e) });
    }
  })();
  return true; // async reply
});
