"""A pattern without the leading slash (deprecated) matches only addresses
without one, as the router sends them to it."""

from clasp.pattern import match_pattern


def test_a_bare_pattern_matches_only_bare_addresses():
    assert match_pattern("**", "room/a")
    assert not match_pattern("**", "/room/a")
    assert match_pattern("room/*", "room/a")
    assert not match_pattern("room/*", "/room/a")
    assert match_pattern("room/**", "room/a/b")
    assert not match_pattern("**", "")


def test_a_slashed_pattern_matches_only_slashed_addresses():
    assert not match_pattern("/**", "room/a")
    assert not match_pattern("/room/*", "room/a")
    assert match_pattern("/room/*", "/room/a")
