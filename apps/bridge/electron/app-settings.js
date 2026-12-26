// Settings that belong to the app rather than to a patch: whether it keeps
// running with its window closed, and whether it opens at login. Kept in a
// small JSON file in the user data folder, read before any window exists.
const fs = require('fs');
const path = require('path');

const DEFAULTS = { keepRunning: true };

function createAppSettings(app) {
  const file = path.join(app.getPath('userData'), 'bridge-settings.json');
  let stored = { ...DEFAULTS };
  try {
    stored = { ...DEFAULTS, ...JSON.parse(fs.readFileSync(file, 'utf8')) };
  } catch {
    /* first run, or an unreadable file: the defaults */
  }
  const listeners = new Set();

  function get() {
    const login = process.platform === 'linux' ? false : app.getLoginItemSettings().openAtLogin;
    return { keepRunning: stored.keepRunning !== false, openAtLogin: !!login };
  }

  function set(patch) {
    if ('keepRunning' in patch) {
      stored.keepRunning = !!patch.keepRunning;
      try {
        fs.writeFileSync(file, JSON.stringify(stored, null, 2));
      } catch (e) {
        console.error('Could not save the app settings:', e);
      }
    }
    if ('openAtLogin' in patch && process.platform !== 'linux') {
      app.setLoginItemSettings({ openAtLogin: !!patch.openAtLogin });
    }
    const now = get();
    for (const fn of listeners) fn(now);
    return now;
  }

  return { get, set, onChange: (fn) => listeners.add(fn) };
}

module.exports = { createAppSettings };
