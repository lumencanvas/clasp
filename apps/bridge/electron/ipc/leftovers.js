// The Studios this app started, kept in a file in its profile, so that after
// a crash or a force quit the next launch stops the one left running. It
// would hold the Studio's port, and the app would call it another program.
//
// Each entry names the program started and the Bridge that started it. One
// is stopped only when that Bridge is gone and the pid still runs that very
// program: a pid can be reused, and another Bridge's Studio is not ours.

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

/** Whether `pid` runs the program at `exe` (the relay or router started). */
function isStudio(pid, exe) {
  try {
    if (process.platform === 'win32') {
      const out = execFileSync('tasklist', ['/FI', `PID eq ${pid}`, '/FO', 'CSV', '/NH'], { encoding: 'utf8' });
      const image = /^"([^"]+)"/.exec(out.trim())?.[1] ?? '';
      return !!exe && image.toLowerCase() === path.basename(exe).toLowerCase();
    }
    const out = execFileSync('ps', ['-p', String(pid), '-o', 'command='], { encoding: 'utf8' }).trim();
    return !!exe && (out === exe || out.startsWith(`${exe} `));
  } catch {
    return false;
  }
}

/** Whether a process with `pid` is running. */
function isAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return e.code === 'EPERM';
  }
}

/** Leftover Studios recorded in `dir`. */
function createLeftovers(dir, {
  check = isStudio,
  alive = isAlive,
  kill = (pid) => process.kill(pid, 'SIGTERM'),
  self = process.pid,
} = {}) {
  const file = path.join(dir, 'studios-running.json');
  const read = () => {
    try {
      const entries = JSON.parse(fs.readFileSync(file, 'utf8'));
      return Array.isArray(entries)
        ? entries.filter((e) => e && Number.isInteger(e.pid) && Number.isInteger(e.owner) && typeof e.exe === 'string')
        : [];
    } catch {
      return [];
    }
  };
  const write = (entries) => {
    try { fs.writeFileSync(file, JSON.stringify(entries)); } catch { /* a read-only profile */ }
  };

  return {
    remember(pid, exe) {
      if (!Number.isInteger(pid) || typeof exe !== 'string') return;
      write([...read().filter((e) => e.pid !== pid), { pid, exe, owner: self }]);
    },
    forget(pid) {
      write(read().filter((e) => e.pid !== pid));
    },
    /** Stop the Studios an earlier run left; the pids that were stopped. */
    stop() {
      const stopped = [];
      const kept = [];
      for (const e of read()) {
        // Started by a Bridge still running: its Studio, not a leftover.
        if (e.owner !== self && alive(e.owner)) {
          kept.push(e);
          continue;
        }
        if (!check(e.pid, e.exe)) continue;
        try { kill(e.pid); stopped.push(e.pid); } catch { /* gone meanwhile */ }
      }
      write(kept);
      return stopped;
    },
  };
}

let shared = null;
let stoppedOnce = null;

function leftovers() {
  if (!shared) shared = createLeftovers(require('electron').app.getPath('userData'));
  return shared;
}

/**
 * Once a run, before the first Studio starts: stop those a crash left.
 * Resolves to how many were stopped (0 on later calls).
 */
function stopLeftoversOnce() {
  if (stoppedOnce) return Promise.resolve(0);
  stoppedOnce = Promise.resolve().then(() => {
    const stopped = leftovers().stop();
    if (stopped.length) console.log(`Stopped ${stopped.length} Studio(s) left running by an earlier run`);
    return stopped.length;
  });
  return stoppedOnce;
}

module.exports = { createLeftovers, isStudio, leftovers, stopLeftoversOnce };
