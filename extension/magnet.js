// Sends clicked magnet: links to the Download Manager app; if it declines, the browser's normal handling runs.
(() => {
  const handler = (e) => {
    if (e.defaultPrevented || e.ctrlKey || e.shiftKey || e.altKey || e.metaKey) return;
    if (e.type === 'click' ? e.button !== 0 : e.button !== 1) return;
    const a = e.target && e.target.closest && e.target.closest('a[href^="magnet:" i]');
    if (!a) return;
    let alive = false;
    try { alive = !!chrome.runtime.id; } catch { /* extension reloaded */ }
    if (!alive) return; // let the click through
    e.preventDefault();
    e.stopPropagation();
    const href = a.href;
    const fallback = () => { location.href = href; };
    try {
      chrome.runtime.sendMessage({ type: 'magnet', url: href, referer: location.href }, (r) => {
        void chrome.runtime.lastError;
        if (!r || r.ok !== true) fallback();
      });
    } catch { fallback(); }
  };
  document.addEventListener('click', handler, true);
  document.addEventListener('auxclick', handler, true);
})();
