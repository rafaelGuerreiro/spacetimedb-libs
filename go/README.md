# Go for SpacetimeDB

Three small Go modules for SpacetimeDB 2.x. They use no code generation and no reflection.

| Module | Import path | What it does |
| --- | --- | --- |
| [`bsatn`](bsatn) | `github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn` | BSATN encoder and decoder, plus `Identity`, `ConnectionID`, `Timestamp` and `ScheduleAt`. |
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

```go
package main

import (
	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bindings"
	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

type Player struct {
	ID   uint64
	Name string
}

var players = bindings.NewTable(bindings.TableDef[Player]{
	Name:       "player",
	Access:     bindings.Public,
	PrimaryKey: "id",
	AutoInc:    "id",
	Indexes:    []bindings.IndexDef{{Columns: []string{"name"}, Unique: true}},
	Columns:    []bindings.Field{bindings.Col("id", bindings.U64), bindings.Col("name", bindings.String)},
	Encode:     func(w *bsatn.Writer, p Player) { w.U64(p.ID); w.String(p.Name) },
	Decode:     func(r *bsatn.Reader) Player { return Player{ID: r.U64(), Name: r.String()} },
	// The host writes back only generated values, so say where the id goes.
	SetAutoInc: func(p *Player, r *bsatn.Reader) { p.ID = r.U64() },
})

func init() {
	bindings.Reducer("add_player", []bindings.Field{bindings.Col("name", bindings.String)},
		func(r *bsatn.Reader) string { return r.String() },
		func(ctx *bindings.ReducerContext, name string) error {
			_, err := players.Insert(Player{Name: name})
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

A complete module, with an index lookup, update, delete, lifecycle reducers and a scheduled table, is in
[`bindings/examples/players`](bindings/examples/players).

### Notes

- **Names are verbatim.** The module sets the case-conversion policy to `None`, so `"player"` stays `"player"`.
  Use snake_case names, as clients expect.
- **Declare everything in `var` initializers or `init`.** The host asks for the schema after package init.
- **Insert write-back.** `Insert` and `Update` return the row with the auto-increment column filled in. You supply
  `SetAutoInc` because the host returns only the generated value.
- **Errors.** Returning an error from a reducer rolls back its transaction and sends the message to the caller.
  Host failures are `bindings.Errno` values: `errors.Is(err, bindings.ErrUniqueAlreadyExists)`.
- **Memory.** Use `-gc=conservative`. TinyGo's default for this target never frees memory.
- **Randomness and time.** Modules have no OS clock or entropy. Use `ReducerContext.Timestamp`.

### Not supported yet

Range scans over indexes, procedures, views, HTTP handlers, row-level security, event tables, and enum or
named types in the schema (types are inline). `ReducerContext` has no random number generator yet.

## Use the client

```go
conn, err := sdk.Connect(ctx, sdk.Options{Host: "http://localhost:3000", Database: "players"})
if err != nil { /* ... */ }
defer conn.Close()

players := sdk.NewTable(conn, "player", decodePlayer)
players.OnInsert(func(p Player) { fmt.Println("joined:", p.Name) })

if _, err := conn.Subscribe(ctx, "SELECT * FROM player"); err != nil { /* ... */ }

args := bsatn.NewWriter(16)
args.String("alice")
err = conn.CallReducer(ctx, "add_player", args.Bytes()) // *sdk.ReducerError if the reducer fails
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
