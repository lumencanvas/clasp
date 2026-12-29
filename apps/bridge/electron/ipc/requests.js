// Requests to the bridge service that are matched to their reply by a
// `request_id` (send_signal, list_midi_ports, browse), since several can be
// on their way at once. One tracker for all of them: each claims every
// reply with an id, and ids count up per tracker.

const REQUEST_TIMEOUT_MS = 5000;

function createRequestTracker(timeoutMs = REQUEST_TIMEOUT_MS) {
  const pending = new Map();
  let next = 0;

  function settle(id) {
    const entry = pending.get(id);
    if (!entry) return null;
    clearTimeout(entry.timer);
    pending.delete(id);
    return entry;
  }

  /**
   * Call `send(requestId)`; resolves with the reply's data or rejects. `ms`
   * is how long to wait, for a request that takes longer than most.
   */
  function request(send, ms = timeoutMs) {
    const id = `r${++next}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        settle(id);
        reject(new Error('The bridge service did not answer'));
      }, ms);
      pending.set(id, { resolve, reject, timer });
      try {
        send(id);
      } catch (err) {
        settle(id);
        reject(err);
      }
    });
  }

  /** True if `message` has a request id, so is for no one else. */
  function handle(message) {
    if (message?.request_id == null) return false;
    const entry = settle(message.request_id);
    if (entry && message.type === 'ok') entry.resolve(message.data);
    else if (entry) entry.reject(new Error(message.message || 'The bridge service refused'));
    return true;
  }

  function failAll(reason) {
    for (const id of Array.from(pending.keys())) settle(id).reject(new Error(reason));
  }

  return { request, handle, failAll, size: () => pending.size };
}

module.exports = { createRequestTracker, REQUEST_TIMEOUT_MS };
