// The app's windows show only the app. Log lines and signal values come
// from network peers, so a page that navigated away or opened windows
// could be steered by them: navigation off the app's own page is refused,
// new windows are refused, and links to the CLASP docs open in the
// system browser instead.

const DOCS_HOSTS = new Set(['clasp.to', 'docs.clasp.to']);

/** Whether `url` is an https link to the CLASP site or docs. */
function isDocsUrl(url) {
  try {
    const u = new URL(url);
    return u.protocol === 'https:' && DOCS_HOSTS.has(u.hostname);
  } catch {
    return false;
  }
}

/** Whether `target` is the page `current` shows (only the hash may differ). */
function isSameDocument(current, target) {
  try {
    const a = new URL(current);
    const b = new URL(target);
    a.hash = '';
    b.hash = '';
    return a.href === b.href;
  } catch {
    return false;
  }
}

/** Apply the rules above to one webContents. */
function guardWebContents(contents, openExternal) {
  const onNavigate = (event, url) => {
    if (isSameDocument(contents.getURL(), url)) return;
    event.preventDefault();
    if (isDocsUrl(url)) openExternal(url);
  };
  contents.on('will-navigate', onNavigate);
  contents.on('will-redirect', onNavigate);
  contents.on('will-attach-webview', (event) => event.preventDefault());
  contents.setWindowOpenHandler(({ url }) => {
    if (isDocsUrl(url)) openExternal(url);
    return { action: 'deny' };
  });
}

module.exports = { isDocsUrl, isSameDocument, guardWebContents };
