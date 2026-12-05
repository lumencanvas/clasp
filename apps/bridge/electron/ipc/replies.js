// Waiting for the bridge service's answer to create_bridge.
//
// The service answers every create_bridge with `ok` (data is the bridge's
// info, with its id) or `error` (with the bridge's id in `bridge_id`). The
// app used to send the request and mark the connection running at once, so
// a bridge that failed to start (a missing serial port, a bad address)
// showed as running. Now the start waits for the answer.

const CREATE_REPLY_TIMEOUT_MS = 10000;

/**
 * Pending create_bridge requests by bridge id.
 *
 * `wait(id, send)` calls `send()` and returns a promise for the answer:
 * resolved with the bridge info on `ok`, rejected with the service's message
 * on `error`. A service that never answers for this id (one from before
 * errors named the bridge) is taken to have started it once the timeout
 * passes, which is what the app assumed before it waited.
 */
function createReplyTracker(timeoutMs = CREATE_REPLY_TIMEOUT_MS) {
  const pending = new Map();

  function settle(id) {
    const entry = pending.get(id);
    if (!entry) return null;
    clearTimeout(entry.timer);
    pending.delete(id);
    return entry;
  }

  function wait(id, send) {
    // A second create for the same id supersedes the first.
    const earlier = settle(id);
    if (earlier) earlier.resolve({ id, assumed: true });

    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        settle(id);
        resolve({ id, assumed: true });
      }, timeoutMs);
      pending.set(id, { resolve, reject, timer });
      try {
        send();
      } catch (err) {
        settle(id);
        reject(err);
      }
    });
  }

  /**
   * Handle a message from the service. Returns true if it answered a
   * pending create.
   */
  function handle(message) {
    if (!message) return false;
    if (message.type === 'ok') {
      const id = message.data && message.data.id;
      const entry = id != null ? settle(id) : null;
      if (entry) entry.resolve(message.data);
      return Boolean(entry);
    }
    if (message.type === 'error' && message.bridge_id != null) {
      const entry = settle(message.bridge_id);
      if (entry) {
        entry.reject(new Error(message.message || 'The bridge service could not start this connection'));
      }
      return Boolean(entry);
    }
    return false;
  }

  /** Fail every pending create, for when the service goes away. */
  function failAll(reason) {
    for (const id of Array.from(pending.keys())) {
      settle(id).reject(new Error(reason));
    }
  }

  return { wait, handle, failAll, size: () => pending.size };
}

module.exports = { createReplyTracker, CREATE_REPLY_TIMEOUT_MS };
