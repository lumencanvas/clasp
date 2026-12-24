/** A piece of log text, marked when it matches the search. */
export interface Segment {
  text: string
  mark: boolean
}

/**
 * Split `text` into plain and matching segments for `query`
 * (case-insensitive, literal). The caller renders each segment as text, so
 * markup in log lines (which can come from any peer on the network) is
 * never interpreted.
 */
export function highlightSegments(text: string, query?: string): Segment[] {
  if (!text) return []
  if (!query) return [{ text, mark: false }]
  const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const parts = text.split(new RegExp(`(${escaped})`, 'gi'))
  const out: Segment[] = []
  parts.forEach((part, i) => {
    if (part) out.push({ text: part, mark: i % 2 === 1 })
  })
  return out
}
