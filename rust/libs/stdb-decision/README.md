# stdb-decision

Jev and OpenAI Decisions API client for SpacetimeDB modules. You send a piece of text and questions with a fixed
answer shape, and get probabilities back. Both providers use the same request and response types.

```toml
[dependencies]
stdb-decision = "0.5.0"
# or, for the table-backed workflow:
# stdb-decision = { version = "0.5.0", features = ["queue"] }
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

## API token

Each provider has one token in the private table `stdb_decision_token_v1`. Register it from a reducer of your
own, and check who calls it. The crate has no built-in reducer for this, because any client could call it.

```rust
use stdb_decision::{DecisionProviderV1, DecisionTokenExt};

#[reducer]
fn set_openai_key(ctx: &ReducerContext, api_key: String) -> DbResult<()> {
    require_admin(ctx)?;
    ctx.register_decision_token(DecisionProviderV1::OpenAi, &api_key, None, None)
}
```

The last two arguments override the provider's default endpoint URL (must be `https://`) and model, for example to
reach Jev through a gateway: `Some("https://api.venice.ai/api/v1/decisions")` and `Some("jev-latest")`.

| Provider | Default endpoint | Default model |
|---|---|---|
| `Jev` | `https://api.typesafe.ai/v1/systemone` | `jev-latest` |
| `OpenAi` | `https://api.openai.com/v1/decisions` | `gpt-6-luna` |

## Workflow 1: procedures

Call `decide` from your own procedure. It reads the token, makes the HTTP request and returns the answers.

```rust
use stdb_decision::{DecisionProcedureExt, DecisionRequestV1, DecisionResponseV1};

#[procedure]
fn triage(ctx: &mut ProcedureContext, request: DecisionRequestV1) -> Result<DecisionResponseV1, String> {
    ctx.decide(&request).map_err(|err| err.to_string())
}
```

`decide_with_api_key(&self, api_key, &request)` does the same with a key you manage yourself.

## Workflow 2: tables and a handler (feature `queue`)

Queue the request from any reducer, and handle the answer when it returns.

```rust
use stdb_decision::{DecisionCompletedV1, DecisionQueueExt, DecisionOutcomeV1};

#[reducer]
fn open_ticket(ctx: &ReducerContext, text: String) -> DbResult<()> {
    let ticket_id = insert_ticket(ctx, &text)?;
    // `tag` comes back in the handler. Use it to find your row.
    ctx.request_decision(triage_request(text), &ticket_id.to_string())?;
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

- The feature is opt-in because it needs a `#[stdb_signal::route]` function in the module. Without one, a module that
  uses it fails to link (`undefined symbol: __stdb_signal_dispatch_v1`).
- `request_decision` fails right away if the request is invalid or the provider has no token.
- A provider or network failure is not lost: it is saved as `DecisionOutcomeV1::Failed` and the handler runs.
- The handler runs once per request. The result stays in `stdb_decision_result_v1`: delete the row when you have
  used it.

### Retry

`request_decision` tries once. To try again, pass a policy:

```rust
use stdb_decision::DecisionRetryV1;

let retry = DecisionRetryV1 { max_attempts: 3, delay_millis: 5_000 };
ctx.request_decision_with_retry(triage_request(text), &ticket_id.to_string(), retry)?;
```

- `max_attempts` is 1 to 10. `delay_millis` is 2 seconds to 1 hour, counted from the start of one try to the start
  of the next.
- Tried again: no connection, a timeout, a rate limit (429), and provider-side errors (408 and 5xx).
- Final on the first try: a rejected key or request (other 4xx), a missing token, and an answer that doesn't parse.
- SpacetimeDB deletes a scheduled row before its procedure starts. The request therefore lives in its own table
  until the result is saved, and each try schedules the next one before it calls the provider. If a try dies
  half-way or the host restarts, the next one takes over. When no try is left, the outcome is `Failed`.
- The provider can be called more than once for one request. `DecisionCompletedV1::attempts` says how many times.

## Tables and procedures

All tables are private and the crate has no views. Requests and results can hold text that your module built from
data a client must not see, so expose what clients need through your own view (see the
[queue example](https://github.com/rafaelGuerreiro/spacetimedb-libs/blob/v0.5.0/rust/examples/decision-queue/src/lib.rs)).

| Name | Kind | Feature | Purpose |
|---|---|---|---|
| `stdb_decision_token_v1` | private table | always | API token per provider |
| `stdb_decision_request_v1` | private table | `queue` | requests that have no outcome yet |
| `stdb_decision_attempt_v1` | private scheduled table | `queue` | one row per scheduled try |
| `stdb_decision_result_v1` | private table | `queue` | outcome of each request |
| `stdb_decision_attempt_run_v1` | scheduled procedure | `queue` | calls the provider, saves the result, emits the signal; clients can't call it |

## Limits

- SpacetimeDB cuts a procedure's HTTP request off at 500 ms. A slower answer fails with an error (and is tried
  again if the request has a retry policy).
- An error from the provider carries only the status code. The body goes to the module's debug log, because it can
  echo part of the API key.
- `spacetime build` runs `wasm-opt` on release builds when it is installed. `wasm-opt` 133 writes imports in a compact
  encoding that `spacetime` 2.14.1 can't read, and the publish fails with `invalid leading byte for external kind`.
  This affects any module, not only this crate. Until the CLI reads that encoding, build with `spacetime build -d` or
  use an older `wasm-opt`.
- `state` is plain text up to 1,000,000 bytes, with 1 to 400 questions. Images and structured state are not supported.
- Choice options are strings. Score levels are 2 to 10.
- Jev and the OpenAI Decisions API are in beta. The request and response shapes come from the providers' public docs
  and are covered by unit tests, not by a call with a valid key.
