// Saved settings (servers, bridges, mappings, rules, tokens) live in the
// page's localStorage, which belongs to the page's origin. Up to 4.x the
// packaged page loaded from file://; it now loads from app://bridge (see
// app-protocol.js), where that storage cannot be seen. So on the first start
// the settings are copied to the new origin, once.
//
// The old entries are read from Chromium's files on disk: with the
// grantFileProtocolExtraPrivileges fuse off, a file:// page is denied
// localStorage, so no page (and no DevTools call) can read them any more.

const fs = require('fs');
const path = require('path');
const { readLocalStorage } = require('./leveldb-read');

const PREFIX = 'clasp-bridge-';
const MARKER = 'storage-moved-to-app-origin';
const OLD_ORIGIN = 'file://';

/** The app's entries saved under file://, from the profile in `userData`. */
function readOldEntries(userData) {
  const all = readLocalStorage(path.join(userData, 'Local Storage', 'leveldb'), OLD_ORIGIN);
  return Object.fromEntries(Object.entries(all).filter(([key]) => key.startsWith(PREFIX)));
}

/**
 * Script that stores `entries` in a page's localStorage, leaving keys that
 * already have a value, and returns how many it stored.
 */
function writeEntries(entries) {
  return `(() => {
    const entries = JSON.parse(${JSON.stringify(JSON.stringify(entries))});
    let stored = 0;
    for (const [key, value] of Object.entries(entries)) {
      if (localStorage.getItem(key) === null) {
        localStorage.setItem(key, value);
        stored++;
      }
    }
    return stored;
  })()`;
}

/**
 * Copy the settings saved under file:// to the app origin, unless done
 * before. `blankUrl` is an empty page on the app origin to write them from.
 * Resolves to the number of entries copied. Call it while another window
 * is open: closing its helper window must not be the last window closing.
 */
async function moveFileStorage({ BrowserWindow, userData, blankUrl }) {
  const marker = path.join(userData, MARKER);
  if (fs.existsSync(marker)) return 0;
  const entries = readOldEntries(userData);
  let copied = 0;
  if (Object.keys(entries).length > 0) {
    const win = new BrowserWindow({
      show: false,
      webPreferences: { nodeIntegration: false, contextIsolation: true, sandbox: true },
    });
    try {
      await win.loadURL(blankUrl);
      copied = await win.webContents.executeJavaScript(writeEntries(entries));
      await win.webContents.session.flushStorageData();
    } finally {
      win.destroy();
    }
  }
  fs.writeFileSync(marker, `${new Date().toISOString()} copied ${copied}\n`);
  return copied;
}

module.exports = { moveFileStorage, readOldEntries, writeEntries, MARKER };
