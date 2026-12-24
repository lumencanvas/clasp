#include "ClaspCodec.h"

namespace ClaspCodec {

// Split-free wildcard matcher for CLASP address patterns.
// Patterns use '/' as segment separator.
// As the router delivers: '*' matches within one segment (a whole '*'
// segment is any one segment, 'zone*' a segment starting with "zone"), and a
// whole '**' segment matches zero or more segments in the middle of a
// pattern and one or more at its end.
bool matchPattern(const char* pattern, const char* address) {
  // Both exhausted
  if (*pattern == '\0' && *address == '\0') return true;

  // A whole '**' segment
  if (pattern[0] == '/' && pattern[1] == '*' && pattern[2] == '*' &&
      (pattern[3] == '\0' || pattern[3] == '/')) {
    // Skip the '/**'
    const char* rest = pattern + 3;

    // At the end it needs at least one more segment: '/a/**' is not '/a'.
    if (*rest == '\0') return *address == '/';

    // Try matching rest against every suffix of address
    const char* a = address;
    // Try matching at current position (zero segments)
    if (matchPattern(rest, a)) return true;
    while (*a != '\0') {
      if (*a == '/') {
        if (matchPattern(rest, a)) return true;
      }
      a++;
    }
    return false;
  }

  // Leading '**' (at start of pattern)
  if (pattern[0] == '*' && pattern[1] == '*') {
    const char* rest = pattern + 2;
    if (*rest == '\0') return true;

    const char* a = address;
    if (matchPattern(rest, a)) return true;
    while (*a != '\0') {
      if (*a == '/') {
        if (matchPattern(rest, a)) return true;
      }
      a++;
    }
    return false;
  }

  // Both at a '/' separator -- advance both
  if (*pattern == '/' && *address == '/') {
    return matchPattern(pattern + 1, address + 1);
  }

  // '*' matches any run of characters within the current segment: try
  // each end up to the next '/'.
  if (*pattern == '*') {
    const char* rest = pattern + 1;
    const char* a = address;
    for (;;) {
      if (matchPattern(rest, a)) return true;
      if (*a == '\0' || *a == '/') return false;
      a++;
    }
  }

  // Literal character match
  if (*pattern != '\0' && *address != '\0' && *pattern == *address) {
    return matchPattern(pattern + 1, address + 1);
  }

  return false;
}

} // namespace ClaspCodec
