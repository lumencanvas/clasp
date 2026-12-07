/**
 * Whether `address` matches a subscription pattern, as the router delivers:
 * `*` matches within one segment (`zone*` matches `zone` and `zone5`), a
 * trailing `**` one or more segments, and a `**` in the middle
 * (`/a/**` + `/b`) zero or more.
 */
export function matchPattern(pattern: string, address: string): boolean {
  let regex = '';
  for (let i = 0; i < pattern.length; ) {
    if (pattern.startsWith('/**/', i)) {
      // Any number of segments, none included; further `**/` add nothing.
      regex += '(?:/.*)?/';
      i += 4;
      while (pattern.startsWith('**/', i)) i += 3;
    } else if (pattern.startsWith('**', i)) {
      regex += '.*';
      i += 2;
    } else if (pattern[i] === '*') {
      regex += '[^/]*';
      i += 1;
    } else {
      regex += pattern[i].replace(/[.+?^${}()|[\]\\]/g, '\\$&');
      i += 1;
    }
  }
  return new RegExp(`^${regex}$`).test(address);
}
