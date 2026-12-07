const cache = new Map<string, RegExp>()
const MAX_CACHE = 1000
const accessOrder: string[] = []

export function compilePattern(pattern: string): RegExp {
  const cached = cache.get(pattern)
  if (cached) {
    // Move to end of access order
    const idx = accessOrder.indexOf(pattern)
    if (idx !== -1) accessOrder.splice(idx, 1)
    accessOrder.push(pattern)
    return cached
  }

  const regex = patternRegex(pattern)

  // Evict if at capacity
  if (cache.size >= MAX_CACHE) {
    const oldest = accessOrder.shift()
    if (oldest) cache.delete(oldest)
  }

  cache.set(pattern, regex)
  accessOrder.push(pattern)
  return regex
}

export function matchPattern(pattern: string, address: string): boolean {
  return compilePattern(pattern).test(address)
}

export function clearPatternCache(): void {
  cache.clear()
  accessOrder.length = 0
}

/**
 * The regular expression for a pattern, as the router delivers: `*` matches
 * within one segment (`zone*` matches `zone` and `zone5`, and `zone**` is no
 * different), a whole `**` segment at the end one or more segments, and one
 * in the middle (`/a/**` + `/b`) zero or more. The same as `matchPattern` in
 * @clasp-to/core.
 */
function patternRegex(pattern: string): RegExp {
  const wholeGlobstar = (at: number) =>
    pattern.startsWith('/**', at) && (at + 3 === pattern.length || pattern[at + 3] === '/')
  let regex = ''
  for (let i = 0; i < pattern.length; ) {
    if (wholeGlobstar(i)) {
      // A run of whole `**` segments reads as one.
      while (wholeGlobstar(i)) i += 3
      regex += i === pattern.length ? '/.*' : '(?:/.*)?'
    } else if (pattern[i] === '*') {
      regex += '[^/]*'
      while (pattern[i] === '*') i += 1
    } else {
      regex += pattern[i].replace(/[.+?^${}()|[\]\\]/g, '\\$&')
      i += 1
    }
  }
  return new RegExp(`^${regex}$`)
}
