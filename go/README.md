# Go for SpacetimeDB

Three small Go modules for SpacetimeDB 2.x. Rows and reducer arguments are plain Go structs, so there is no code generation.

| Module | Import path | What it does |
| --- | --- | --- |
| [`bsatn`](bsatn) | `github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn` | BSATN encoder and decoder that maps Go structs by reflection, plus `Identity`, `ConnectionID`, `Timestamp` and `ScheduleAt`. |
| [`bindings`](bindings) | `github.com/rafaelGuerreiro/spacetimedb-libs/go/bindings` | Write a SpacetimeDB **module** (the server side) in Go. |
| [`sdk`](sdk) | `github.com/rafaelGuerreiro/spacetimedb-libs/go/sdk` | Go **client**: connect, subscribe, cache rows, call reducers. |

`bindings` and `sdk` both depend on `bsatn`. Each module has a `replace` for `../bsatn`, so you can build and
test it from its own directory. `go.work` is for editing the three together.

## Requirements

- Go 1.25 or newer.
- [TinyGo](https://tinygo.org) 0.44 or newer, only to build a module. TinyGo needs Go 1.25+.

Standard Go can't build a module. `GOOS=wasip1` imports `wasi_snapshot_preview1` and `GOOS=js` imports `gojs`,
and the SpacetimeDB host provides neither: it rejects the module with `unknown import`. TinyGo's `wasm-unknown`
target emits no host imports.

## Write a module

Rows and reducer arguments are structs. Struct tags configure columns, like attributes on a Rust struct.

```go
package main

import (
	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bindings"
	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

type Player struct {
	ID       uint64 `stdb:"primary_key,auto_inc"`
	Name     string `stdb:"unique"`
	JoinedAt bsatn.Timestamp
}

type AddPlayer struct{ Name string }

var (
	players       = bindings.NewTable[Player]("player", bindings.Public())
	playersByName = bindings.Unique[string](players, "name")
)

func init() {
	bindings.Reducer("add_player", func(ctx *bindings.ReducerContext, a AddPlayer) error {
		_, err := players.Insert(Player{Name: a.Name, JoinedAt: ctx.Timestamp})
		return err
	})
}

func main() {} // never runs; the host calls the exported reducers
```

Build and publish:

```bash
tinygo build -target=wasm-unknown -gc=conservative -o players.wasm .
spacetime publish --bin-path players.wasm players
```

A complete module, with lookups, update, delete, lifecycle reducers and a scheduled table, is in
[`bindings/examples/players`](bindings/examples/players).

### Struct tags

Put `stdb:"..."` on row fields. Options are comma separated.

| Option | Meaning |
| --- | --- |
| `primary_key` | The primary key. Implies a unique index. |
| `unique` | A unique index on the column. |
| `index` | A BTree index on the column. |
| `auto_inc` | The host fills the column when it is zero on insert. Needs `primary_key` or `unique`. |
| `name=foo` | Column or parameter name. The default is the snake_case field name, so `JoinedAt` is `joined_at`. |
| `-` | Skip the field. Unexported fields are skipped too. |

Multi-column indexes are table options: `bindings.WithIndex("team", "score")` and `bindings.WithUniqueIndex(...)`.

### Supported types

`bool`, `int8`-`int64`, `uint8`-`uint64`, `float32`, `float64`, `string`, slices, structs, and pointers for
options (`*string` is `Option<String>`). Also `bsatn.Identity`, `ConnectionID`, `Timestamp`, `TimeDuration`,
`ScheduleAt`, `U128`, `I128`, `U256` and `I256`. `int` and `uint` are rejected because their size varies.
An unsupported type panics when the table or reducer is declared, so the module can't publish by mistake.

### Scheduled tables

```go
type Tick struct {
	ID uint64           `stdb:"primary_key,auto_inc"`
	At bsatn.ScheduleAt // exactly one ScheduleAt column
}

var ticks = bindings.NewTable[Tick]("tick_schedule", bindings.ScheduledBy("tick"))

func init() {
	bindings.ScheduledReducer("tick", ticks, func(ctx *bindings.ReducerContext, t Tick) error { /* ... */ })
}
```

`ScheduledReducer` rejects callers other than the module's own scheduler, as `ctx.require_private_access()` does in Rust.

### Notes

- **Names are verbatim.** The module sets the case-conversion policy to `None`, so `"player"` stays `"player"`.
  Use snake_case table names, as clients expect.
- **Declare everything in `var` initializers or `init`.** The host asks for the schema after package init.
- **Errors.** Returning an error from a reducer rolls back its transaction and sends the message to the caller.
  Host failures are `bindings.Errno` values: `errors.Is(err, bindings.ErrUniqueAlreadyExists)`.
- **Memory.** Use `-gc=conservative`. TinyGo's default for this target never frees memory.
- **Randomness and time.** Modules have no OS clock or entropy. Use `ReducerContext.Timestamp`.
- **Reflection.** Rows are encoded with `reflect`, which TinyGo supports for these types. It costs some size
  (the example module is about 0.7 MB before optimization).

### Not supported yet

Sum types and enums, index range scans, procedures, views, HTTP handlers, row-level security and event tables.
Types are inline rather than named. `ReducerContext` has no random number generator yet.

## Use the client

The client reads and writes the same structs.

```go
type Player struct {
	ID       uint64
	Name     string
	JoinedAt bsatn.Timestamp
}

type AddPlayer struct{ Name string }

conn, err := sdk.Connect(ctx, sdk.Options{Host: "http://localhost:3000", Database: "players"})
if err != nil { /* ... */ }
defer conn.Close()

players, err := sdk.NewTable[Player](conn, "player")
players.OnInsert(func(p Player) { fmt.Println("joined:", p.Name) })

_, err = conn.Subscribe(ctx, "SELECT * FROM player")

err = sdk.CallReducer(ctx, conn, "add_player", AddPlayer{Name: "alice"}) // *sdk.ReducerError if it fails
found, err := sdk.Query[Player](ctx, conn, "player", "SELECT * FROM player WHERE name = 'alice'")
```

- Create tables with `sdk.NewTable` **before** `Subscribe`, so no event is missed.
- Callbacks run on one goroutine, in server order. They may call `Connection` methods.
- `CallReducer` returns after the cache reflects the reducer's changes.
- A row that fails to decode ends the connection (`Done` closes, `Err` explains), because it means your row type
  no longer matches the server schema.
- The SDK asks the server not to compress messages. gzip is decoded if sent; brotli is not supported.
- Not yet: reconnecting, procedures, update callbacks (an update is a delete plus an insert), and
  `SubscribeBatch`.

[`sdk/examples/players`](sdk/examples/players) is a runnable client for the sample module.

## Development

```bash
cd go/bsatn    && gofmt -l . && go vet ./... && go test -race ./...
cd go/bindings && gofmt -l . && go vet ./... && go test -race ./...
cd go/sdk      && gofmt -l . && go vet ./... && go test -race ./...
```

To check a module end to end against a throwaway server:

```bash
spacetime start --in-memory --listen-addr 127.0.0.1:3911 &
cd go/bindings
tinygo build -target=wasm-unknown -gc=conservative -o /tmp/players.wasm ./examples/players
spacetime publish --anonymous --yes --server http://127.0.0.1:3911 --bin-path /tmp/players.wasm players
cd ../sdk && go run ./examples/players -host http://127.0.0.1:3911 -db players -add alice
```
