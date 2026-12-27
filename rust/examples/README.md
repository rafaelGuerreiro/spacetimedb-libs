# Examples

Runnable SpacetimeDB modules that use the crates in `libs/`.

| Example | Shows |
|---|---|
| [`decision-procedure`](decision-procedure/src/lib.rs) | `stdb-decision` workflow 1: a procedure asks Jev or OpenAI and returns the answer to the caller |
| [`decision-queue`](decision-queue/src/lib.rs) | `stdb-decision` workflow 2 (feature `queue`): a reducer queues the request with a retry policy, a `stdb-signal` handler saves the answer on the ticket, and the module's own view shows it to its owner |
| [`decision-live-check`](decision-live-check/src/lib.rs) | probes and a queue stage for [`live-check.sh`](../libs/stdb-decision/scripts/live-check.sh), which calls both providers by hand with real keys and never runs in CI |
| [`push`](push/src/lib.rs) | Register an FCM installation and queue a self-targeted test notification. See the [deployment guide](../libs/stdb-push/README.md). |

The examples are workspace members, so `cargo test --workspace` runs their unit tests and
`cargo check --workspace --target wasm32-unknown-unknown` builds them. They are never published.

## Try one

Pick a module and a database name. The commands below use the queue example.

```bash
spacetime start
```

```bash
spacetime build -d -p rust/examples/decision-queue
```

The API key is set when you publish, from a shell variable that the module declares. Rotate it later with
`--env-only`.

```bash
STDB_DECISION_OPENAI_API_KEY="$YOUR_KEY" spacetime publish -s local --bin-path rust/target/wasm32-unknown-unknown/debug/example_decision_queue.wasm -y triage-queue
```

The queue example also lets a caller register a key of their own with `set_my_api_key`. That key wins over the module's.
Enum arguments use camelCase variant names: `{"jev": {}}` or `{"openAi": {}}`.

```bash
spacetime call -s local triage-queue open_ticket '{"openAi": {}}' '"I cancelled on the 28th and I am still being charged."'
```

```bash
spacetime sql -s local triage-queue 'SELECT * FROM vw_ticket_v1'
```

For `decision-procedure`, call `triage` instead. It returns the triage to the caller.

- The commands use debug builds (`spacetime build -d`). A release build runs `wasm-opt` when it is installed, and
  `wasm-opt` 133 writes imports in an encoding that `spacetime` 2.14.1 can't read
  (`invalid leading byte for external kind`). This affects any module, not only these examples.
- A wrong key is not a crash: the ticket gets a `failed` status and the status code of the provider's reply.
- Both examples let any caller spend your API budget. Add authentication and a rate limit before you publish one.
