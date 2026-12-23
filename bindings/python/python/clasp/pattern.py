"""Subscription pattern matching, as the router delivers."""

import fnmatch
from typing import List


def match_pattern(pattern: str, address: str) -> bool:
    """
    Match address against CLASP pattern.

    Patterns:
      /exact/path  - Exact match
      /path/*      - Matches single segment (no /)
      /path/zone*  - Matches a segment starting with "zone"
      /path/**     - Matches one or more segments
      /a/**/b      - A ** in the middle matches zero or more segments

    Examples:
      /test/* matches /test/foo but not /test/foo/bar
      /test/** matches /test/foo, /test/foo/bar, but not /test
    """
    # A pattern without the leading "/" (deprecated, as 4.x apps wrote
    # them) is given only addresses without one: the router sends each
    # address back in the spelling of the subscription it matched.
    if pattern and not pattern.startswith('/'):
        if not address or address.startswith('/'):
            return False
        pattern, address = '/' + pattern, '/' + address

    # Exact match
    if pattern == address:
        return True

    # Split into segments
    pattern_parts = pattern.split('/')
    address_parts = address.split('/')

    return _match_segments(pattern_parts, address_parts)


def _match_segments(pattern_parts: List[str], address_parts: List[str]) -> bool:
    """Recursively match pattern segments against address segments."""
    pi = 0  # pattern index
    ai = 0  # address index

    while pi < len(pattern_parts):
        p = pattern_parts[pi]

        if p == '**':
            # ** can match zero or more segments
            # Try matching 0, 1, 2, ... segments
            remaining_pattern = pattern_parts[pi + 1:]

            if not remaining_pattern:
                # ** at the end matches one or more remaining segments
                return ai < len(address_parts)

            # Try matching from current position onwards
            for skip in range(len(address_parts) - ai + 1):
                if _match_segments(remaining_pattern, address_parts[ai + skip:]):
                    return True
            return False

        elif p == '*':
            # * matches exactly one non-empty segment
            if ai >= len(address_parts):
                return False
            if not address_parts[ai]:  # Empty segment
                return False
            pi += 1
            ai += 1

        else:
            # Exact segment match, or a segment glob such as zone*
            if ai >= len(address_parts):
                return False
            if '*' in p:
                if not fnmatch.fnmatchcase(address_parts[ai], p):
                    return False
            elif p != address_parts[ai]:
                return False
            pi += 1
            ai += 1

    # Pattern consumed, check if address is also consumed
    return ai == len(address_parts)
