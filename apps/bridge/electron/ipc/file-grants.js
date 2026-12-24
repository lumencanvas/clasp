// The renderer may read only files the user picked in an open dialog and
// write only files the user picked in a save dialog. It used to reach any
// path under the home directory (`startsWith` on a few roots), so anything
// that got script into the renderer could rewrite shell profiles or SSH
// keys.

const path = require('path');

function createFileGrants() {
  const readable = new Set();
  const writable = new Set();
  const norm = (p) => (typeof p === 'string' && p ? path.resolve(p) : null);
  return {
    /** Record the paths an open dialog returned. */
    grantRead(paths) {
      for (const p of paths || []) {
        const n = norm(p);
        if (n) readable.add(n);
      }
    },
    /** Record the path a save dialog returned. */
    grantWrite(p) {
      const n = norm(p);
      if (n) writable.add(n);
    },
    canRead(p) {
      const n = norm(p);
      return n !== null && readable.has(n);
    },
    canWrite(p) {
      const n = norm(p);
      return n !== null && writable.has(n);
    },
  };
}

module.exports = { createFileGrants };
