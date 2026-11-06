# stdb-sdk

Python client SDK for SpacetimeDB 2.x.

## Status

Early scaffold. What exists today is `stdb_sdk.protocol`: the `v2.bsatn.spacetimedb` subprotocol name and
`build_subscribe_url`, which builds the `subscribe` websocket URL the same way the Rust SDK does.

```python
from stdb_sdk import Compression, build_subscribe_url

build_subscribe_url("http://localhost:3000", "my-game", compression=Compression.NONE)
# 'ws://localhost:3000/v1/database/my-game/subscribe?compression=None'
```

The auth token is not part of the URL. Send it in the `Authorization: Bearer` header.

## Next

BSATN codec, v2 message types, and the websocket connection. The connection needs a websocket library, which is
not added yet.
