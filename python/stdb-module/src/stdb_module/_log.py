"""Logging to the host console. Messages show up in `spacetime logs`."""

import sys

from stdb_module import _host

_ERROR, _WARN, _INFO, _DEBUG = 0, 1, 2, 3


class Log:
    def error(self, message: object) -> None:
        _host.backend().log(_ERROR, str(message))

    def warn(self, message: object) -> None:
        _host.backend().log(_WARN, str(message))

    def info(self, message: object) -> None:
        _host.backend().log(_INFO, str(message))

    def debug(self, message: object) -> None:
        _host.backend().log(_DEBUG, str(message))


log = Log()


class _Stream:
    """A file-like object that sends each finished line to the host log."""

    def __init__(self, level: int) -> None:
        self._level = level
        self._pending = ""

    def write(self, text: str) -> int:
        self._pending += text
        *lines, self._pending = self._pending.split("\n")
        for line in lines:
            _host.backend().log(self._level, line)
        return len(text)

    def flush(self) -> None:
        if self._pending:
            _host.backend().log(self._level, self._pending)
            self._pending = ""


def redirect_streams() -> None:
    """Make `print()` and uncaught `sys.stderr` writes show up in the host log. The runtime calls this."""
    sys.stdout = _Stream(_INFO)
    sys.stderr = _Stream(_ERROR)
