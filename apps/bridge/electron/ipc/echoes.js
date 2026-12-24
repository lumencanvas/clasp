// Values a bridge SET on the router and has not seen come back yet.
//
// The router delivers a SET to every subscriber, the writer included, so a
// bridge subscribed to its own namespace gets its own input back. Each
// delivery that matches one of these is dropped once, so it does not go
// straight back out to the device it came from. A later write of the same
// value by someone else still goes out. The same rule as `clasp bridge`
// (crates/clasp-cli/src/bridge.rs).
//
// The router may refuse or coalesce a SET, so an entry only lasts
// ECHO_WINDOW_MS; one that never came back cannot hide a real value later.

const ECHO_WINDOW_MS = 3000;
const MAX_PENDING = 64;
const SWEEP_AT = 1024;

/** A string equal for equal values, whatever the order of map keys. */
function valueKey(value) {
  return JSON.stringify(value, (_key, v) => {
    if (typeof v === 'bigint') return `${v}n`;
    if (v instanceof Uint8Array) return Array.from(v);
    if (v && typeof v === 'object' && !Array.isArray(v)) {
      return Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : 1)));
    }
    return v;
  }) ?? 'null';
}

function createEchoes(now = Date.now) {
  const pending = new Map(); // address -> [{ key, at }]

  function live(entries) {
    return entries.filter((e) => now() - e.at < ECHO_WINDOW_MS);
  }

  function sent(address, value) {
    if (pending.size > SWEEP_AT) {
      for (const [addr, entries] of pending) {
        const kept = live(entries);
        if (kept.length) pending.set(addr, kept);
        else pending.delete(addr);
      }
    }
    const entries = pending.get(address) || [];
    if (entries.length === MAX_PENDING) entries.shift();
    entries.push({ key: valueKey(value), at: now() });
    pending.set(address, entries);
  }

  /** True, once, when this delivery is the echo of a value the bridge sent. */
  function isEcho(address, value) {
    const entries = pending.get(address);
    if (!entries) return false;
    const kept = live(entries);
    const i = kept.findIndex((e) => e.key === valueKey(value));
    if (i >= 0) kept.splice(i, 1);
    if (kept.length) pending.set(address, kept);
    else pending.delete(address);
    return i >= 0;
  }

  return { sent, isEcho };
}

module.exports = { createEchoes, valueKey, ECHO_WINDOW_MS };
