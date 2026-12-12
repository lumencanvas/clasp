"""The package version is written in two places; they must agree."""

import re
from pathlib import Path

import clasp


def test_version_matches_pyproject():
    pyproject = Path(__file__).resolve().parent.parent / "pyproject.toml"
    declared = re.search(r'^version = "([^"]+)"', pyproject.read_text(), re.M).group(1)
    assert clasp.__version__ == declared
