"""Connection parameters of the SpacetimeDB v2 binary websocket protocol.

Values come from `spacetimedb-sdk` 2.13 (`websocket.rs`) and `spacetimedb-client-api-messages`.
"""

from enum import StrEnum
from typing import Final
from urllib.parse import SplitResult, urlencode, urlsplit, urlunsplit

# Sent as the `Sec-WebSocket-Protocol` header.
BIN_PROTOCOL: Final = "v2.bsatn.spacetimedb"

_SCHEME_TO_WS: Final = {"ws": "ws", "wss": "wss", "http": "ws", "https": "wss"}
_CONNECTION_ID_HEX_LEN: Final = 32


class Compression(StrEnum):
    NONE = "None"
    GZIP = "Gzip"
    BROTLI = "Brotli"


def build_subscribe_url(
    host: str,
    database: str,
    *,
    compression: Compression = Compression.BROTLI,
    connection_id: str | None = None,
    confirmed: bool | None = None,
) -> str:
    """Build the websocket URL of a database's `subscribe` route.

    The auth token is deliberately not part of the URL, send it in the `Authorization` header instead
    so it does not end up in logs.
    """
    parts = urlsplit(host)
    scheme = _SCHEME_TO_WS.get(parts.scheme or "ws")
    if scheme is None:
        msg = f"unsupported scheme {parts.scheme!r} in host {host!r}, expected one of {sorted(_SCHEME_TO_WS)}"
        raise ValueError(msg)
    if parts.query:
        msg = f"host {host!r} must not contain a query string, got {parts.query!r}"
        raise ValueError(msg)
    if not database:
        msg = "database must not be empty"
        raise ValueError(msg)
    if connection_id is not None and len(connection_id) != _CONNECTION_ID_HEX_LEN:
        msg = f"connection_id must be {_CONNECTION_ID_HEX_LEN} hex characters, got {len(connection_id)}"
        raise ValueError(msg)

    query: dict[str, str] = {"compression": compression.value}
    if connection_id is not None:
        query["connection_id"] = connection_id
    if confirmed is not None:
        query["confirmed"] = "true" if confirmed else "false"

    base_path = parts.path if parts.path.endswith("/") else f"{parts.path}/"
    return urlunsplit(SplitResult(scheme, parts.netloc, f"{base_path}v1/database/{database}/subscribe", urlencode(query), ""))
