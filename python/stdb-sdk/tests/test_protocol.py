import pytest

from stdb_sdk.protocol import BIN_PROTOCOL, Compression, build_subscribe_url


def test_protocol_is_v2_bsatn() -> None:
    assert BIN_PROTOCOL == "v2.bsatn.spacetimedb"


@pytest.mark.parametrize(
    ("host", "expected_prefix"),
    [
        ("http://localhost:3000", "ws://localhost:3000/"),
        ("https://maincloud.spacetimedb.com", "wss://maincloud.spacetimedb.com/"),
        ("ws://localhost:3000", "ws://localhost:3000/"),
    ],
)
def test_http_schemes_map_to_websocket_schemes(host: str, expected_prefix: str) -> None:
    assert build_subscribe_url(host, "game").startswith(f"{expected_prefix}v1/database/game/subscribe")


def test_default_compression_is_brotli_like_the_rust_sdk() -> None:
    assert build_subscribe_url("ws://h", "db").endswith("?compression=Brotli")


def test_optional_params_are_appended_in_order() -> None:
    connection_id = "ab" * 16

    url = build_subscribe_url("ws://h", "db", compression=Compression.NONE, connection_id=connection_id, confirmed=False)

    assert url == f"ws://h/v1/database/db/subscribe?compression=None&connection_id={connection_id}&confirmed=false"


def test_host_path_prefix_is_kept() -> None:
    assert build_subscribe_url("ws://h/prefix", "db").startswith("ws://h/prefix/v1/database/db/subscribe")


def test_unknown_scheme_is_rejected() -> None:
    with pytest.raises(ValueError, match="ftp"):
        build_subscribe_url("ftp://h", "db")


def test_query_in_host_is_rejected() -> None:
    with pytest.raises(ValueError, match="query"):
        build_subscribe_url("ws://h?token=secret", "db")


def test_empty_database_is_rejected() -> None:
    with pytest.raises(ValueError, match="database"):
        build_subscribe_url("ws://h", "")


def test_short_connection_id_is_rejected() -> None:
    with pytest.raises(ValueError, match="connection_id"):
        build_subscribe_url("ws://h", "db", connection_id="abc")
