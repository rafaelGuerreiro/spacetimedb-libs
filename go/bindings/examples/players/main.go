// Command players is a sample SpacetimeDB module written in Go.
//
// Build it with TinyGo, which emits wasm without WASI imports:
//
//	tinygo build -target=wasm-unknown -gc=conservative -o players.wasm ./examples/players
//	spacetime publish --bin-path players.wasm players
package main

import (
	"errors"
	"fmt"
	"time"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bindings"
	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// Status is an enum: a sum type whose variants carry no data.
type Status uint8

const (
	Online Status = iota
	Away
)

// Content is a sum type whose variants carry data: each variant is a struct implementing it.
type Content interface{ isContent() }

type Text struct{ Body string }
type Emoji struct{ Code uint32 }

func (Text) isContent()  {}
func (Emoji) isContent() {}

// Sum types register once, before the tables that use them.
var (
	_ = bsatn.RegisterEnum[Status]("Online", "Away")
	_ = bsatn.RegisterSum[Content](bsatn.Variant[Text]("Text"), bsatn.Variant[Emoji]("Emoji"))
)

type Player struct {
	ID       uint64 `stdb:"primary_key,auto_inc"`
	Name     string `stdb:"unique"`
	JoinedAt bsatn.Timestamp
	Owner    bsatn.Identity `stdb:"index"`
	Status   Status
}

type Message struct {
	ID     uint64 `stdb:"primary_key,auto_inc"`
	Author uint64 `stdb:"index"`
	Body   Content
}

// Tick rows are a schedule queue: the host runs "tick" when ScheduledAt is due.
type Tick struct {
	ScheduledID uint64 `stdb:"primary_key,auto_inc"`
	ScheduledAt bsatn.ScheduleAt
}

var (
	players        = bindings.NewTable[Player]("player", bindings.Public())
	playersByID    = bindings.Unique[uint64](players, "id")
	playersByName  = bindings.Unique[string](players, "name")
	playersByOwner = bindings.BTree[bsatn.Identity](players, "owner")
	messages       = bindings.NewTable[Message]("message", bindings.Public())
	ticks          = bindings.NewTable[Tick]("tick_schedule", bindings.ScheduledBy("tick"))
)

type AddPlayer struct{ Name string }

type RenamePlayer struct {
	ID   uint64
	Name string
}

type RemovePlayer struct{ Name string }

type SetStatus struct {
	ID     uint64
	Status Status
}

type Say struct {
	Author uint64
	Body   Content
}

type IDRange struct{ Min, Max uint64 }

func init() {
	bindings.OnInit(func(ctx *bindings.ReducerContext) error {
		bindings.Logf(bindings.LogInfo, "players module initialized by %s", ctx.Sender)
		_, err := ticks.Insert(Tick{ScheduledAt: bsatn.ScheduleAt{Interval: bsatn.TimeDurationFromDuration(time.Hour)}})
		return err
	})

	bindings.OnClientConnected(func(ctx *bindings.ReducerContext) error {
		bindings.Logf(bindings.LogInfo, "client connected: %s", ctx.Sender)
		return nil
	})

	bindings.Reducer("add_player", func(ctx *bindings.ReducerContext, a AddPlayer) error {
		if a.Name == "" {
			return errors.New("name must not be empty")
		}
		p, err := players.Insert(Player{Name: a.Name, JoinedAt: ctx.Timestamp, Owner: ctx.Sender})
		if err != nil {
			return err
		}
		bindings.Logf(bindings.LogInfo, "added player %d (%s)", p.ID, p.Name)
		return nil
	})

	bindings.Reducer("rename_player", func(_ *bindings.ReducerContext, a RenamePlayer) error {
		p, found, err := playersByID.Find(a.ID)
		if err != nil {
			return err
		}
		if !found {
			return fmt.Errorf("player %d does not exist", a.ID)
		}
		p.Name = a.Name
		_, err = playersByID.Update(p)
		return err
	})

	bindings.Reducer("remove_player", func(_ *bindings.ReducerContext, a RemovePlayer) error {
		n, err := playersByName.Delete(a.Name)
		if err != nil {
			return err
		}
		if n == 0 {
			return fmt.Errorf("no player named %q", a.Name)
		}
		return nil
	})

	bindings.Reducer("set_status", func(_ *bindings.ReducerContext, a SetStatus) error {
		p, found, err := playersByID.Find(a.ID)
		if err != nil {
			return err
		}
		if !found {
			return fmt.Errorf("player %d does not exist", a.ID)
		}
		p.Status = a.Status
		_, err = playersByID.Update(p)
		return err
	})

	bindings.Reducer("say", func(_ *bindings.ReducerContext, a Say) error {
		_, err := messages.Insert(Message{Author: a.Author, Body: a.Body})
		return err
	})

	// A range scan over the primary key: players with Min <= id <= Max.
	bindings.Reducer("remove_players_in_range", func(_ *bindings.ReducerContext, r IDRange) error {
		_, err := playersByID.DeleteRange(bindings.Included(r.Min), bindings.Included(r.Max))
		return err
	})

	// A view is a read-only, per-caller query that clients subscribe to like a table.
	bindings.View("my_players", func(ctx *bindings.ViewContext, _ struct{}) ([]Player, error) {
		return playersByOwner.Filter(ctx.Sender)
	})

	// An anonymous view is the same for every client.
	bindings.AnonymousView("early_players", func(_ *bindings.AnonymousViewContext, r IDRange) ([]Player, error) {
		return playersByID.Range(bindings.Included(r.Min), bindings.Included(r.Max))
	})

	// A procedure returns a value and runs its table access in a transaction it opens itself.
	bindings.Procedure("count_players", func(ctx *bindings.ProcedureContext, _ struct{}) (uint64, error) {
		var n uint64
		err := ctx.WithTx(func() (err error) {
			n, err = players.Count()
			return err
		})
		return n, err
	})

	// Procedures can return any encodable value, here a list of rows from a range scan.
	bindings.Procedure("players_between", func(ctx *bindings.ProcedureContext, r IDRange) ([]Player, error) {
		var out []Player
		err := ctx.WithTx(func() (err error) {
			out, err = playersByID.Range(bindings.Included(r.Min), bindings.Included(r.Max))
			return err
		})
		return out, err
	})

	bindings.ScheduledReducer("tick", ticks, func(_ *bindings.ReducerContext, t Tick) error {
		count, err := players.Count()
		if err != nil {
			return err
		}
		bindings.Logf(bindings.LogInfo, "tick %d: %d players", t.ScheduledID, count)
		return nil
	})
}

// main is required by the Go toolchain but never runs: the host calls the exported reducers.
func main() {}
