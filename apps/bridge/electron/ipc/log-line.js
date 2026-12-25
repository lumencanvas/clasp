// One line a Studio printed, made readable: colour codes stripped, the
// level read from the relay's and router's own format (tracing), and their
// timestamp dropped, as the app stamps each line itself.

const ANSI = /\x1b\[[0-9;]*[A-Za-z]/g;
const TRACING = /^\s*\d{4}-\d\d-\d\dT[\d:.]+Z?\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s+(.*)$/;
const LEVELS = { TRACE: 'debug', DEBUG: 'debug', INFO: 'info', WARN: 'warning', ERROR: 'error' };

/** `{ level, message }` for a raw line; `fallback` when it has no level. */
function parseLogLine(raw, fallback = 'info') {
  const text = String(raw).replace(ANSI, '').trimEnd();
  const m = TRACING.exec(text);
  if (m) return { level: LEVELS[m[1]], message: m[2] };
  if (/\b(error|panicked)\b/i.test(text)) return { level: 'error', message: text };
  if (/\bwarn(ing)?\b/i.test(text)) return { level: 'warning', message: text };
  return { level: fallback, message: text };
}

module.exports = { parseLogLine };
