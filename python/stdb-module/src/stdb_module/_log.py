"""Logging to the host console. Messages show up in `spacetime logs`."""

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
