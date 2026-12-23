/**
 * Whether `address` matches a subscription pattern, as the router delivers:
 * `*` matches within one segment (`zone*` matches `zone` and `zone5`, and
 * `zone**` is no different), a whole `**` segment at the end one or more
 * segments, and one in the middle (`/a/**` + `/b`) zero or more.
 */
export function matchPattern(pattern: string, address: string): boolean {
  // A pattern without the leading `/` (deprecated, as 4.x apps wrote them)
  // is given only addresses without one: the router sends each address back
  // in the spelling of the subscription it matched.
  if (pattern !== '' && !pattern.startsWith('/')) {
    return address !== '' && !address.startsWith('/') && patternRegex(`/${pattern}`).test(`/${address}`);
  }
  return patternRegex(pattern).test(address);
}

/** The regular expression for a pattern, as {@link matchPattern} reads it. */
export function patternRegex(pattern: string): RegExp {
  const wholeGlobstar = (at: number) =>
    pattern.startsWith('/**', at) && (at + 3 === pattern.length || pattern[at + 3] === '/');
  let regex = '';
  for (let i = 0; i < pattern.length; ) {
    if (wholeGlobstar(i)) {
      // A run of whole `**` segments reads as one.
      while (wholeGlobstar(i)) i += 3;
      regex += i === pattern.length ? '/.*' : '(?:/.*)?';
    } else if (pattern[i] === '*') {
      regex += '[^/]*';
      while (pattern[i] === '*') i += 1;
    } else {
      regex += pattern[i].replace(/[.+?^${}()|[\]\\]/g, '\\$&');
      i += 1;
    }
  }
  return new RegExp(`^${regex}$`);
}
