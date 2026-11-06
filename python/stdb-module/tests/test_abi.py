import pytest

from stdb_module.abi import connection_id_from_parts, identity_from_parts


def test_identity_is_little_endian_with_lowest_bytes_first() -> None:
    identity = identity_from_parts(0x0807060504030201, 0x100F0E0D0C0B0A09, 0x1817161514131211, 0x201F1E1D1C1B1A19)

    assert identity == bytes(range(1, 33))


def test_identity_rejects_part_outside_u64() -> None:
    with pytest.raises(ValueError, match="sender part 2"):
        identity_from_parts(0, 0, 1 << 64, 0)


def test_connection_id_rebuilds_little_endian_bytes() -> None:
    assert connection_id_from_parts(0x0807060504030201, 0x100F0E0D0C0B0A09) == bytes(range(1, 17))


def test_all_zero_connection_id_means_no_connection() -> None:
    assert connection_id_from_parts(0, 0) is None


def test_connection_id_rejects_negative_part() -> None:
    with pytest.raises(ValueError, match="conn_id part 0"):
        connection_id_from_parts(-1, 0)
