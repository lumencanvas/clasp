"""Errors the client raises or reports."""

from typing import Optional


class ClaspError(Exception):
    """CLASP client error"""
    pass


class RouterError(ClaspError):
    """An ERROR the router sent: a write the token may not make (301), a
    rate limit (429) and so on. It goes to on_error callbacks, or to the
    log when there are none. ``address`` is the address it is about, if
    any."""

    def __init__(self, code: int, message: str, address: Optional[str] = None):
        text = f"CLASP error {code}: {message}"
        if address:
            text += f" ({address})"
        super().__init__(text)
        self.code = code
        self.address = address


class TokenRefusedError(RouterError):
    """The router refused the token before WELCOME: ERROR 300 (unauthorized)
    or 302 (expired). Connecting again with the same token cannot succeed,
    so the client stops reconnecting; get a new token and connect again."""


class NotFoundError(ClaspError):
    """A GET for an address with no value (or none this client may see).

    Raised at once by routers 5.0 and later; an older router does not answer
    such a GET, which then fails with a plain ClaspError("Get timeout").
    """
    pass
