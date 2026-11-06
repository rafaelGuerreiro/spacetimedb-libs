# Examples

Runnable SpacetimeDB modules that use the crates in `libs/`. Each one is a ticket triage: a customer message goes in,
and a refund probability, the team that should handle it, and an urgency score come out.

| Example | Shows |
|---|---|
| [`decision-procedure`](decision-procedure/src/lib.rs) | `stdb-decision` workflow 1: a procedure asks Jev or OpenAI and returns the answer to the caller |
| [`decision-queue`](decision-queue/src/lib.rs) | `stdb-decision` workflow 2 (feature `queue`): a reducer queues the request, a `stdb-signal` handler saves the answer on the ticket, and a view shows it to its owner |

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

```bash
spacetime publish -s local --bin-path rust/target/wasm32-unknown-unknown/debug/example_decision_queue.wasm -y triage-queue
```

Register an API key. Enum arguments use camelCase variant names: `{"jev": {}}` or `{"openAi": {}}`. Only the identity
that published the module may set it.

```bash
spacetime call -s local triage-queue set_decision_token '{"openAi": {}}' '"sk-..."'
```

```bash
spacetime call -s local triage-queue open_ticket '{"openAi": {}}' '"I cancelled on the 28th and I am still being charged."'
```

```bash
spacetime sql -s local triage-queue 'SELECT * FROM vw_ticket_v1'
```

For `decision-procedure`, call `triage` instead. It returns the triage to the caller.

- Use debug builds (`spacetime build -d`, as above). With `spacetime` 2.14.1 a release build of a module whose procedure
  makes an HTTP call fails to parse (`invalid leading byte for external kind`) after the `wasm-opt` step. A minimal module
  with one HTTP procedure and no `stdb-*` crate fails the same way, so this is not specific to these examples.
- A wrong key is not a crash: the ticket gets a `failed` status and the status code of the provider's reply.
- Both examples let any caller spend your API budget. Add authentication and a rate limit before you publish one.
