// The packaged app loads its page from app://bridge/ instead of file://, so
// the grantFileProtocolExtraPrivileges fuse can stay off: a file:// page
// would otherwise get file access beyond its own folder. The handler serves
// only files inside dist/.

const path = require('path');
const { pathToFileURL } = require('url');

const SCHEME = 'app';
const HOST = 'bridge';
const START_URL = `${SCHEME}://${HOST}/index.html`;

/**
 * The file under `root` that `url` names, or null if it names anything
 * else: another host, a path outside `root`, or no file at all.
 */
function resolveAppPath(root, url) {
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.protocol !== `${SCHEME}:` || parsed.host !== HOST) return null;
  let pathname;
  try {
    pathname = decodeURIComponent(parsed.pathname);
  } catch {
    return null;
  }
  if (pathname.includes('\0')) return null;
  const file = path.resolve(root, '.' + (pathname === '/' ? '/index.html' : pathname));
  const relative = path.relative(root, file);
  if (!relative || relative.startsWith('..') || path.isAbsolute(relative)) return null;
  return file;
}

/** Register the scheme. Call before the app is ready. */
function registerAppScheme(protocol) {
  protocol.registerSchemesAsPrivileged([
    { scheme: SCHEME, privileges: { standard: true, secure: true, supportFetchAPI: true } },
  ]);
}

/** Serve `root` on the scheme. Call once the app is ready. */
function serveApp(protocol, net, root) {
  protocol.handle(SCHEME, (request) => {
    const file = resolveAppPath(root, request.url);
    if (!file) return new Response('Not found', { status: 404 });
    // A file that is not there is a 404, not a failed load.
    return net
      .fetch(pathToFileURL(file).toString())
      .catch(() => new Response('Not found', { status: 404 }));
  });
}

module.exports = { START_URL, resolveAppPath, registerAppScheme, serveApp };
