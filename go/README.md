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

A complete module, with lookups, ranges, update, delete, an enum and a sum type, views, a procedure, lifecycle
reducers and a scheduled table, is in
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
`ScheduleAt`, `U128`, `I128`, `U256` and `I256`, and enums and sums (below). `int` and `uint` are rejected because
their size varies. Recursive types are rejected.
An unsupported type panics when the table or reducer is declared, so the module can't publish by mistake.

SpacetimeDB requires every struct, enum and sum to be a named type, so a struct used as a column, a nested field or
a view's rows must be a named Go type. Two different Go types with the same name conflict: rename one.

### Enums and sum types

Go has no tagged unions, so they are declared once with `bsatn.RegisterEnum` and `bsatn.RegisterSum`. An enum is an
integer type, and a sum is an interface with one struct type per variant:

```go
type Status uint8

const (
	Online Status = iota
	Away
)

type Content interface{ isContent() }
type Text struct{ Body string }
type Emoji struct{ Code uint32 }

func (Text) isContent()  {}
func (Emoji) isContent() {}

var (
	_ = bsatn.RegisterEnum[Status]("Online", "Away")
	_ = bsatn.RegisterSum[Content](bsatn.Variant[Text]("Text"), bsatn.Variant[Emoji]("Emoji"))
)
```

A variant's tag is its position, so keep the order stable. Register before the tables and reducers that use the
type: package-level variables initialize in source order within a file. The client registers the same types.

### Index scans and ranges

`Unique[K]` and `BTree[K]` handles filter by an exact key. Both also scan ranges, in index order, using
`Included`, `Excluded` and `Unbounded` bounds:

```go
byRank := bindings.BTree[uint32](players, "rank")
top, err := byRank.Range(bindings.Included(uint32(90)), bindings.Unbounded[uint32]())
n, err := byRank.DeleteRange(bindings.Unbounded[uint32](), bindings.Excluded(uint32(10)))
```

For a multi-column index, `bindings.Scan` fixes the leading columns with a prefix struct and ranges over the next one:

```go
type Team struct{ Team string }
rows, err := bindings.Scan(byTeamRank, Team{"red"}, bindings.Included(uint32(10)), bindings.Unbounded[uint32]())
```

`bindings.DeleteScan` deletes what `Scan` would return. Key, prefix and range types are checked against the columns.

### Views

A view is a read-only query that clients subscribe to like a table (`SELECT * FROM my_players`). The row type is a
table's row struct or any named struct.

```go
bindings.View("my_players", func(ctx *bindings.ViewContext, _ struct{}) ([]Player, error) {
	return playersByOwner.Filter(ctx.Sender) // computed per caller
})

bindings.AnonymousView("top_players", func(_ *bindings.AnonymousViewContext, _ struct{}) ([]Player, error) {
	return byRank.Range(bindings.Included(uint32(90)), bindings.Unbounded[uint32]())
})
```

`bindings.OptionalView` returns at most one row. A view that returns an error traps, because the host has no way to
report one; the error is written to the module log first. Views are public. Views can take arguments (an `Args`
struct); query one with `SELECT * FROM my_view(1, 2)`. In my tests on SpacetimeDB 2.14.1, a one-off query of a view
with arguments over the websocket returned no rows until the same view had been queried once over HTTP SQL, while
subscriptions to views without arguments worked at once. That looks like host behavior, so test the access path you
plan to use.

### Procedures

A procedure returns a value and isn't wrapped in a transaction: open one with `ctx.WithTx`, which commits when the
callback returns nil and aborts on an error.

```go
bindings.Procedure("count_players", func(ctx *bindings.ProcedureContext, _ struct{}) (uint64, error) {
	var n uint64
	err := ctx.WithTx(func() (err error) { n, err = players.Count(); return err })
	return n, err
})
```

A procedure that returns an error traps (and logs the error), because the host expects a value of the return type.
To report failures to the caller, put them in the return value. There is no HTTP client or sleep yet.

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

HTTP handlers and outgoing HTTP requests from procedures, row-level security, event tables, private views,
index scans on non-BTree indexes, and view primary keys. `ReducerContext` has no random number generator yet.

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
count, err := sdk.CallProcedure[struct{}, uint64](ctx, conn, "count_players", struct{}{})
```

Enums, sums and views work too: register the same enum and sum types the module uses, in the same order, then
`sdk.NewTable` the view's name and subscribe to `SELECT * FROM <view>`.

- Create tables with `sdk.NewTable` **before** `Subscribe`, so no event is missed.
- Callbacks run on one goroutine, in server order. They may call `Connection` methods.
- `CallReducer` returns after the cache reflects the reducer's changes.
- A row that fails to decode ends the connection (`Done` closes, `Err` explains), because it means your row type
  no longer matches the server schema.
- The SDK asks the server not to compress messages. gzip is decoded if sent; brotli is not supported.
- Not yet: reconnecting, update callbacks (an update is a delete plus an insert), and `SubscribeBatch`.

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
