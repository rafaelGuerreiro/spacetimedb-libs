# stdb-decision

Jev and OpenAI Decisions API client for SpacetimeDB modules. You send a piece of text and questions with a fixed
answer shape, and get probabilities back. Both providers use the same request and response types.

```toml
[dependencies]
stdb-decision = "0.4.0"
# or, for the table-backed workflow:
# stdb-decision = { version = "0.4.0", features = ["queue"] }
```

The latest published version is 0.4.0. To try the unreleased code, depend on this repository:

```toml
[dependencies]
stdb-decision = { git = "https://github.com/rafaelGuerreiro/spacetimedb-libs", features = ["queue"] }
```

## Question types

| Kind | Answer |
|---|---|
| `Predicate` | probability that the statement is true |
| `Choice(Vec<DecisionChoiceV1>)` | the selected option, its confidence and a probability per option |
| `Score(Vec<DecisionLevelV1>)` | a probability-weighted level index, its confidence and a probability per level |

Any question can come back as `Refusal`. The other questions in the request still have answers.

```rust
use stdb_decision::{DecisionChoiceV1, DecisionProviderV1, DecisionQuestionV1, DecisionRequestV1};

let request = DecisionRequestV1 {
    provider: DecisionProviderV1::OpenAi,
    state: "I cancelled my subscription on the 28th and I'm still being charged.".to_string(),
    questions: vec![
        DecisionQuestionV1::predicate("refund_needed", "Does this customer need a refund?"),
        DecisionQuestionV1::choice(
            "team",
            "Which team should handle this?",
            vec![
                DecisionChoiceV1 { value: "billing".into(), description: Some("Payments and charges".into()) },
                DecisionChoiceV1 { value: "technical".into(), description: None },
            ],
        ),
    ],
};
```

Question names must be unique. Answers come back in question order.

## API keys

The keys live in your module's environment (`spacetimedb::env`), not in a table. The crate never declares or reads
the environment: your module reads the values and passes a `DecisionCredentials` to the crate for each call.

Add the variables to the module's one `#[spacetimedb::env]` struct. The recommended names are
`STDB_DECISION_JEV_API_KEY` and `STDB_DECISION_OPENAI_API_KEY`. Avoid a plain `OPENAI_API_KEY`: the CLI forwards the
declared names from the publisher's shell, so a personal key that is already exported would land in the database
without anyone noticing.

```rust
use spacetimedb::{Environment, env};
use stdb_decision::{DecisionCredentials, DecisionProviderV1};
use stdb_error::DbResult;

#[env]
pub struct Env {
    pub STDB_DECISION_JEV_API_KEY: Option<String>,
    pub STDB_DECISION_OPENAI_API_KEY: Option<String>,
}

fn credentials_for(env: &Environment, provider: DecisionProviderV1) -> DbResult<DecisionCredentials> {
    match provider {
        DecisionProviderV1::Jev => DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", env.STDB_DECISION_JEV_API_KEY()),
        DecisionProviderV1::OpenAi => {
            DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", env.STDB_DECISION_OPENAI_API_KEY())
        },
    }
}
```

- With `Option<String>`, the module publishes without the key, and a call fails with
  `E404: decision API key STDB_DECISION_OPENAI_API_KEY is not set; set it when you publish`. With a plain `String`,
  the publish itself is refused until the value is set.
- A key that is not declared in the env struct is not an error value: reading it panics in the host. Declare every key
  you read.
- `DecisionCredentials::new(api_key)` builds credentials from a value you got another way. The key must be 1 to 512
  visible ASCII characters.
- Override the endpoint or the model, for example to reach Jev through a gateway:
  `DecisionCredentials::new(key)?.endpoint_url("https://api.venice.ai/api/v1/decisions")?.model("jev-latest")?`.
  The endpoint must start with `https://`, because the key is sent along. Declare your own env variables for these if
  you want to set them at publish time.
- Set the per-try HTTP timeout with `.timeout(Duration::from_secs(20))?`. The default is 10 seconds and the range is 1
  to 180 seconds. See [Timeouts](#timeouts).
- Errors name the field or the variable, never the value. `Debug` on `DecisionCredentials` hides the key, and the type
  is not a `SpacetimeType`, so it can't be stored in a table or returned from a reducer by accident.
- No text the provider sends back reaches an error, a log line or a response. The body of a failed call is never
  read, errors describe a bad body without quoting it, and a response carries the model the request named and the
  option values and level labels of your own questions.

| Provider | Default endpoint | Default model |
|---|---|---|
| `Jev` | `https://api.typesafe.ai/v1/systemone` | `jev-latest` |
| `OpenAi` | `https://api.openai.com/v1/decisions` | `gpt-6-luna` |

### The credentials function (feature `queue`)

A queued request runs later, in a scheduled procedure that has no caller to read the key from. Mark one function with
`#[stdb_decision::credentials]` and the crate calls it whenever it needs the key:

```rust
#[stdb_decision::credentials]
fn credentials_for(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    DecisionCredentials::new(find_key(ctx, query)?)
}
```

`DecisionKeyQuery` holds `provider`, `requester` (the identity that queued the request) and `credential_ref` (the text
the caller passed to `request_decision`, such as `"user"`, `"team:42"` or `"system"`; empty means the app's default).
It holds nothing secret. The function can read `ctx.env` and the module's own tables.

- `request_decision` calls it when the request is queued, with the reducer's own `ctx`, so a missing key fails in
  the reducer that asked.
- The scheduled procedure calls it again before each try, inside a transaction. A rotated key is used by the next try.
  A key that was deleted in the meantime ends the request as `Failed` with the error the function returned, unless
  the function falls back to another key. The crate caches nothing.
- The function only reads. In a scheduled try its transaction commits, so a write there would be saved.
- `ctx.sender()` is the module itself in a scheduled try. Use `query.requester` to know who asked, never `ctx.sender()`.
- The text of the error the function returns ends up in the `Failed` result row, so it must never include a key.
- The key is never written to a table of the crate. The queued request keeps `requester` and `credential_ref` only.
- No function is a link error (`undefined symbol: __stdb_decision_credentials_v1`). Two are rejected on wasm.
- Native tests call `stdb_decision::set_native_credentials(Some(credentials_for))`.

Pick the shape that fits your app.

**System keys only.** Ignore the query and read the env, as in `credentials_for` above:

```rust
#[stdb_decision::credentials]
fn credentials_for(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    match query.provider {
        DecisionProviderV1::Jev => DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", ctx.env.STDB_DECISION_JEV_API_KEY()),
        DecisionProviderV1::OpenAi => {
            DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", ctx.env.STDB_DECISION_OPENAI_API_KEY())
        },
    }
}
```

**Users bring their own key.** The app keeps the keys in a private table, one row per owner and provider, and sets
them through an authorized reducer. Look the row up by `query.provider` too, or a key for one provider is sent to the
other:

```rust
#[table(accessor = user_api_key_v1, name = "user_api_key_v1", private)]
pub struct UserApiKeyV1 {
    #[primary_key]
    #[auto_inc]
    pub key_id: u64,
    #[index(btree)]
    pub owner: Identity,
    pub provider: DecisionProviderV1,
    pub api_key: String,
}

fn user_key(ctx: &ReducerContext, query: &DecisionKeyQuery) -> Option<String> {
    ctx.db
        .user_api_key_v1()
        .owner()
        .filter(query.requester)
        .find(|row| row.provider == query.provider)
        .map(|row| row.api_key)
}

#[stdb_decision::credentials]
fn credentials_for(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    let Some(api_key) = user_key(ctx, query) else {
        return Err(DbError::NotFound("register your API key first".to_string()));
    };
    DecisionCredentials::new(api_key)
}
```

**Both: the user's key, else the system key.** The reference is your own vocabulary: the crate gives no meaning to
any value. Here `SYSTEM_KEY_REF` forces the env key:

```rust
const SYSTEM_KEY_REF: &str = "system";

#[stdb_decision::credentials]
fn credentials_for(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    let user_key = (query.credential_ref != SYSTEM_KEY_REF).then(|| user_key(ctx, query)).flatten();
    if let Some(api_key) = user_key {
        return DecisionCredentials::new(api_key);
    }
    match query.provider {
        DecisionProviderV1::Jev => DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", ctx.env.STDB_DECISION_JEV_API_KEY()),
        DecisionProviderV1::OpenAi => {
            DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", ctx.env.STDB_DECISION_OPENAI_API_KEY())
        },
    }
}
```

Queue with `ctx.request_decision(request, &tag, SYSTEM_KEY_REF)`, or with `""` for the default. The
[queue example](https://github.com/rafaelGuerreiro/spacetimedb-libs/blob/master/rust/examples/decision-queue/src/lib.rs)
runs this shape.

If you keep keys in your own table:

- Keep the table `private` and give it no view, so no client can subscribe to it.
- Set it only through a reducer that checks who calls it. A caller must only be able to write their own row, or an
  admin must write it.
- Never log a key and never return it from a reducer, procedure or view.
- The text of an error your function returns is saved in the `Failed` result row, and a view of yours can expose that
  row. Never put a key or another user secret in it.
- Keys in a table are stored in plaintext, like env values: whoever can read private tables can read them.

## How to set the keys

Set a key when you publish, from a shell variable that has the declared name:

```bash
STDB_DECISION_OPENAI_API_KEY="$OPENAI_KEY_FROM_YOUR_VAULT" spacetime publish my-database
```

- The CLI forwards only the shell variables that the module declares. A shell value wins over a stored one, even
  when it is empty.
- Rotate a key without uploading the module again: `STDB_DECISION_OPENAI_API_KEY=... spacetime publish --env-only my-database`.
  Remove one with `--unset-env STDB_DECISION_OPENAI_API_KEY`.
- To avoid typing it, put the values in `spacetime.local.json` (an `env` map) and add `spacetime.local.json` to
  `.gitignore`. Never commit it. `spacetime.json` is meant to be committed, so keep keys out of it.
- Values are kept across ordinary publishes. `spacetime publish --delete-data` wipes them with the data, so set the
  keys again.
- Values are stored in plaintext. The database owner and collaborators with private-table read access can read them (`spacetime env list`
  prints them), and anyone who can publish can change them. Treat everyone with that access as someone who holds
  the key.
- Your module is the other way out: never return the key from a reducer, procedure or view, and never log it.

## Upgrading from the token table

Earlier versions kept the key in the private table `stdb_decision_token_v1`, set with `register_decision_token`.
That table, `DecisionTokenExt`, `decide_with_api_key` and the table-backed `decide` are gone. `decide` now takes
credentials: `ctx.decide(&credentials, &request)`. With feature `queue`, `request_decision` and
`request_decision_with_retry` take a `credential_ref` argument (pass `""` for none), and the module needs a
`#[stdb_decision::credentials]` function. `stdb_decision_request_v1` gains a `credential_ref` column with an empty
default, which the publish adds to existing rows.

The upgrade removes tables, and on SpacetimeDB 2.17 an in-place publish that removes a table that still has rows is
blocked. Two old tables can hold rows:

- `stdb_decision_token_v1`, the token table of this crate.
- `admin_v1`, which the old examples filled in their `init` reducer. Your own module may have a similar table.

Pick one way:

1. **Clear the rows first.** Publish the old schema once more with a cleanup reducer of your own that checks who calls
   it and deletes every row of both tables (`remove_decision_token` for each provider, and a delete of the `admin_v1`
   rows). Call it, then publish the new version, which removes the tables. Keep `admin_v1` if you still use it: a
   staged upgrade can leave that table in place and drop only the token table.
2. **Publish over the data.** On a development database, publish with `--delete-data`. This wipes every table and
   also the env values, so set the keys again after it.

Then declare the env variables and set the keys as above.

## Workflow 1: procedures

Call `decide` from your own procedure. Build the credentials from `ctx.env`, then it makes the HTTP request and
returns the answers.

```rust
use stdb_decision::{DecisionProcedureExt, DecisionRequestV1, DecisionResponseV1};

#[procedure]
fn triage(ctx: &mut ProcedureContext, request: DecisionRequestV1) -> Result<DecisionResponseV1, String> {
    let credentials = credentials_for(&ctx.env, request.provider).map_err(|err| err.to_string())?;
    ctx.decide(&credentials, &request).map_err(|err| err.to_string())
}
```

## Workflow 2: tables and a handler (feature `queue`)

Queue the request from any reducer, and handle the answer when it returns.

```rust
use stdb_decision::{DecisionCompletedV1, DecisionQueueExt, DecisionOutcomeV1};

#[reducer]
fn open_ticket(ctx: &ReducerContext, text: String) -> DbResult<()> {
    let ticket_id = insert_ticket(ctx, &text)?;
    // `tag` comes back in the handler. Use it to find your row.
    ctx.request_decision(triage_request(text), &ticket_id.to_string(), "")?;
    Ok(())
}
```

`dispatcher!` was removed in 0.5.0: put `#[stdb_signal::route]` on the route function instead.

The handler is a function in your `stdb-signal` route. It runs in its own transaction, like a reducer. An `Err`
from it rolls back its writes.

```rust
#[stdb_signal::route]
fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    if let Some(done) = dispatch.emitted::<DecisionCompletedV1>() {
        return on_decision(ctx, done);
    }
    Ok(())
}

fn on_decision(ctx: &ReducerContext, done: &DecisionCompletedV1) -> DbResult<()> {
    match &done.outcome {
        DecisionOutcomeV1::Succeeded(response) => apply_triage(ctx, &done.tag, response),
        DecisionOutcomeV1::Failed(message) => mark_triage_failed(ctx, &done.tag, message),
    }
}
```

- The feature is opt-in because it needs a `#[stdb_signal::route]` function and a `#[stdb_decision::credentials]`
  function in the module. Without a route, a module that uses it fails to link (`undefined symbol: __stdb_signal_dispatch_v1`).
- `request_decision` fails right away if the request is invalid (`credential_ref` is 0 to 128 characters) or the credentials function fails, for example with `E404` because the key is not set.
- A provider or network failure is not lost: it is saved as `DecisionOutcomeV1::Failed` and the handler runs.
- The handler runs once per request. The result stays in `stdb_decision_result_v1`: delete the row when you have
  used it.

### Retry

`request_decision` tries once. To try again, pass a policy:

```rust
use stdb_decision::DecisionRetryV1;

let retry = DecisionRetryV1 { max_attempts: 3, delay_millis: 15_000 };
ctx.request_decision_with_retry(triage_request(text), &ticket_id.to_string(), "", retry)?;
```

- `max_attempts` is 1 to 10. `delay_millis` is 2 seconds to 1 hour, counted from the start of one try to the start
  of the next.
- Each try schedules the next one before its HTTP call, after the greater of `delay_millis` and the timeout returned by
  the credentials function plus 5 seconds for the host to start the call. With the default 10-second timeout, a
  `delay_millis` of 5,000 schedules the next try after 15 seconds.
- The host gives no signal when a call ends, so a call that starts late can still be running when the next try
  starts. Tries are at-least-once and can overlap; a decision call has no effect on the provider's side, so that only
  costs an extra call.
- The first valid answer from any try ends the request, even one that arrives after a later try started.
- A failure counts only from the latest try. When no other try was started, it ends the request at once. Otherwise
  the request ends as `Failed` when its next scheduled try fires, unless a call still in flight answers first.
- When every try was started and no terminal outcome or pending failure was recorded by the time the next scheduled
  try fires, the request waits at least 185 seconds more for a late answer, then ends as `Failed`. An answer that
  arrives after the request ended is dropped.
- `max_attempts` and the delay give a planning estimate, not a wall-clock bound: the timeout raises the effective
  delay, the scheduler can dispatch late, and a try that dies while the credentials function runs is recovered after
  at least 185 seconds. The application deadline is the actual cutoff.
- Tried again: no connection, a timeout, a rate limit (429), and provider-side errors (408 and 5xx).
- Final on the first try: a rejected key or request (other 4xx), a key the credentials function can't supply, and an answer that doesn't parse.
- SpacetimeDB deletes a scheduled row before its procedure starts. The request therefore lives in its own table
  until the result is saved, and each try schedules the next one before it calls the provider. If a try dies
  half-way or the host restarts, the next one takes over.
- The handler runs once per request. `DecisionCompletedV1::attempts` says how many tries were started.

## Decisions in a realtime loop

A module that keeps a fast loop (a tick, or a reducer that runs often) can still ask a slow provider for decisions, if
the answer is never waited for inside the loop. The loop asks, keeps running on a default, and applies an answer only
if it is still wanted.

- **A typed decider with boundary validation.** Put the provider behind one function that takes your own typed input and
  returns your own typed decision. Build the `DecisionRequestV1` inside it, map the answers into your type, and check
  every value at that boundary: a probability between 0 and 1, a choice that is one of your options, a score inside
  the level range. A `Refusal` is a normal answer, not an error. Nothing outside the decider sees provider types.
- **Dispatch off the tick or reducer.** A reducer cannot wait for HTTP, so queue the request (`request_decision`) or call a
  procedure, and return. The tick never blocks on the provider.
- **Explicit deadlines.** Decide how old an answer may be before it is useless and store that deadline with your own
  row. The per-try timeout limits the HTTP call, but a late start or a retry can still hold a procedure past your
  deadline, so the timeout and `max_attempts` times the effective delay are planning bounds, not guarantees. Treat your
  deadline as the cutoff and pick a policy that usually fits inside it. Set the per-try timeout
  (`DecisionCredentials::timeout`) no longer than your deadline. That keeps most calls inside it but does not bound a
  late start or a retry, so keep your in-flight cap conservative.
- **Reject expired or superseded results by request id.** Keep the `request_id` that `request_decision` returned on the
  entity (or use the `tag`). When the result arrives, apply it only if the id is still the one the entity is waiting for
  and the deadline has not passed. A newer request replaces the stored id, so an older answer finds a different id and
  is dropped. Delete the result row either way.
- **Deterministic fallback.** Every entity has a rule that needs no provider: the previous decision, a fixed default or a
  simple heuristic. Use it while a request is in flight, after a `Failed` outcome, and after a rejected result. The
  loop must behave the same with the provider switched off.
- **Per-entity cadence and in-flight limits.** Allow at most one request in flight per entity, and a minimum time between
  requests for it. Skip the call when one is pending or the last one is too recent, and cap the number of requests in
  flight across the module. Without that, a busy loop turns into a flood of calls.
- **Tests.** Cover the loop with a fake decider that returns fixed decisions, so the validation, the deadline, the
  request id check and the fallback are tested without a network. Test the provider path (the request you build, the
  answers you map, a refusal, a rejected key, an unreachable endpoint) with real-provider integration tests that run by
  hand and never in CI. `scripts/live-check.sh` in this crate is one of those. The fake belongs in your tests or
  examples: the crate ships no mock provider.

Cost controls are optional and only make sense for a provider that publishes explicit limits (a rate limit, a quota or a
price per call). If yours does, count requests per window in a table of your own and stop queueing past your budget,
using the fallback instead.

## Live check

`scripts/live-check.sh` calls Jev and OpenAI Decisions through the `decision-live-check` example module. It runs by
hand with real keys and is not part of CI. It covers each question kind, a refusal, a missing key, a rejected key, an
unreachable endpoint, the latency of each call, and the queue (see below).

```bash
STDB_DECISION_JEV_API_KEY="$YOUR_JEV_KEY" STDB_DECISION_OPENAI_API_KEY="$YOUR_OPENAI_KEY" \
  rust/libs/stdb-decision/scripts/live-check.sh my-live-check-db
```

- It needs `spacetime` and a running server (`local` unless `SPACETIME_SERVER` names another). Use a database name that
  you can throw away.
- It builds the module without a key. A provider whose variable is not set in your shell is skipped.
- The keys reach the module only through the app env (`spacetime publish --env-only`). The script takes the keys out of
  its own environment first, publishes the binary with no key and no config file, and uploads only the key of the
  provider it is testing. A trap removes the values on exit, interrupt or termination. It never prints a key, never
  writes one to disk and discards the output of `spacetime publish`. Do not run it with `set -x`.
- The module reports only the kinds of the answers or a fixed error category. The script reads only the standard output
  of a successful `spacetime call`, and prints a result only when that whole output is exactly one of the expected
  return values: `[0,"answers=..."]` (the `Ok` variant) with known answer kinds, or `[1,"category=..."]` (the `Err`
  variant) with a known category.
  Anything else is reported as unrecognized, so text a provider sends back never reaches the terminal.
- The rejected key and unreachable endpoint stages use an obviously fake key and a `.invalid` host, and the last step
  removes those values. The refusal case asks about something the text cannot answer: a valid provider answer instead of a refusal
  is reported as a note, not a failure.
- The first stage publishes with no keys and expects the `missing-key` category, both for a direct call and for
  queuing a request.
- The queue stages use the example's `live_queue_open` and `live_queue_status` procedures, with a tag that is unique to
  each run. With a real key, a queued request must end as `succeeded` within 60 seconds. Against the `.invalid`
  endpoint, where the example gives each try a 1 second timeout, it must end as `failed` within 10 seconds. In both
  cases the handler must have run exactly once when the outcome arrives and still once 20 seconds later, after the
  follow-up try that the queue schedules (15 seconds after a try starts) has passed. The handler keeps only the
  outcome kind and a run count in a private table, and the script prints only those two values.
- Set `UPGRADE_BASE_WASM` to a build of the example from the base branch to also run an upgrade stage. It publishes
  that build to a new database named `<database>-upgrade-<random>` for each run, queues a request, and waits until the
  base module's log shows that the first try failed (the script only checks for it and prints nothing from the log).
  It then publishes the current build over the same database and expects the request to end as `failed` with one
  handler run. The base build needs the same two procedures, so build it from a checkout of the base branch that holds
  a copy of this example, without the `timeout` call.
  Each upgrade run leaves one database behind, with its env values removed and no key in it. Delete it with
  `spacetime delete -s <server> <database>-upgrade-<random>` (the script prints the exact name).
- If the last step cannot remove the values, the script says so, tries again on exit and exits with a failure.

## Tables and procedures

All tables are private and the crate has no views. Requests and results can hold text that your module built from
data a client must not see, so expose what clients need through your own view (see the
[queue example](https://github.com/rafaelGuerreiro/spacetimedb-libs/blob/master/rust/examples/decision-queue/src/lib.rs)).

| Name | Kind | Feature | Purpose |
|---|---|---|---|
| `stdb_decision_request_v1` | private table | `queue` | requests that have no outcome yet (the requester and the `credential_ref`, never a key) |
| `stdb_decision_attempt_v1` | private scheduled table | `queue` | one row per scheduled try |
| `stdb_decision_result_v1` | private table | `queue` | outcome of each request |
| `stdb_decision_attempt_run_v1` | scheduled procedure | `queue` | calls the provider, saves the result, emits the signal; clients can't call it |

## Timeouts

A procedure's HTTP request has a default timeout of 30 seconds, and SpacetimeDB clamps any timeout a procedure asks
for to 180 seconds. The call holds its procedure instance until it ends, and an abandoned call keeps holding it, so
the crate sets its own per-try timeout instead of relying on the 30 second default.

- The default is 10 seconds: a decision answers in a few seconds, and 10 leaves headroom while freeing the instance three
  times sooner than the platform default. Change it with `DecisionCredentials::timeout`, from 1 to 180 seconds. A larger
  value is rejected with an error that names the field, because the host would cut it to 180 seconds without telling you.
- The timeout covers the whole call, from the first byte sent to the last byte received. A call that runs out of time
  is a transient failure, so a queued request with a retry policy tries again.
- The retry delay is at least the timeout plus 5 seconds (see [Retry](#retry)).

## Limits

- Procedures run on a pool of instances that is separate from the one that runs reducers, so a slow provider does not
  block reducers. See [Timeouts](#timeouts).
- An error from the provider carries only the status code. The body is discarded without being parsed or logged.
- `spacetime build` runs `wasm-opt` on release builds when it is installed. `wasm-opt` 133 writes imports in a compact
  encoding that `spacetime` 2.14.1 can't read, and the publish fails with `invalid leading byte for external kind`.
  This affects any module, not only this crate. Until the CLI reads that encoding, build with `spacetime build -d` or
  use an older `wasm-opt`.
- `state` is plain text up to 1,000,000 bytes, with 1 to 400 questions. Images and structured state are not supported.
- Choice options are strings. Score levels are 2 to 10.
- Jev and the OpenAI Decisions API are in beta. The request and response shapes come from the providers' public docs
  and are covered by unit tests, not by a call with a valid key.
