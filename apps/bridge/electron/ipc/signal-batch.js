// Signals go to the window in batches: one IPC message a frame, not one per
// signal. A lighting desk sends 512 channels 44 times a second, and the
// Studio echoes each, which one message apiece buried the window for good.
// Within a batch a value keeps only its newest (the window shows levels and
// routes them on); an event or stream is kept whole, in order. So is a value
// that turned on or off: a button's 1 and its 0 in one frame both arrive.

const FLUSH_MS = 33;
// The most a batch carries. Past it the oldest go: they were already stale.
const MAX_BATCH = 4096;

/**
 * A batcher that hands `send` an object `{ signals, count }` at most every
 * `flushMs`; `count` is every signal queued, kept or replaced.
 */
function createSignalBatch(send, { flushMs = FLUSH_MS, maxBatch = MAX_BATCH } = {}) {
  let pending = new Map();
  let count = 0;
  let seq = 0;
  let timer = null;

  function flush() {
    timer = null;
    if (!pending.size) return;
    const batch = { signals: [...pending.values()], count };
    pending = new Map();
    count = 0;
    send(batch);
  }

  /** Queue `signal`; `whole` keeps it even when its address comes again. */
  function queue(signal, whole = false) {
    count++;
    const key = whole ? `#${seq++}` : `${signal.bridgeId ?? ''}\u0000${signal.address ?? ''}`;
    const before = pending.get(key);
    // Delete first, so a replaced value moves to the end: the batch stays in
    // the order of the newest of each.
    pending.delete(key);
    if (before && isOn(before.value) !== isOn(signal.value)) pending.set(`#${seq++}`, before);
    pending.set(key, signal);
    if (pending.size > maxBatch) pending.delete(pending.keys().next().value);
    if (!timer) timer = setTimeout(flush, flushMs);
  }

  return { queue, flush };
}

/** Whether a value is on: anything but 0, false, null and the like. */
function isOn(value) {
  return !!value && value !== '0';
}

let shared = null;

/** Send `signal` to the main window in the next batch. */
function sendSignal(getMainWindow, signal, whole = false) {
  if (!shared) {
    shared = createSignalBatch((batch) => getMainWindow()?.webContents.send('signals', batch));
  }
  shared.queue(signal, whole);
}

module.exports = { createSignalBatch, sendSignal };
