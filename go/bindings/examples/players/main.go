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

type Player struct {
	ID       uint64 `stdb:"primary_key,auto_inc"`
	Name     string `stdb:"unique"`
	JoinedAt bsatn.Timestamp
	Owner    bsatn.Identity
}

// Tick rows are a schedule queue: the host runs "tick" when ScheduledAt is due.
type Tick struct {
	ScheduledID uint64 `stdb:"primary_key,auto_inc"`
	ScheduledAt bsatn.ScheduleAt
}

var (
	players       = bindings.NewTable[Player]("player", bindings.Public())
	playersByID   = bindings.Unique[uint64](players, "id")
	playersByName = bindings.Unique[string](players, "name")
	ticks         = bindings.NewTable[Tick]("tick_schedule", bindings.ScheduledBy("tick"))
)

type AddPlayer struct{ Name string }

type RenamePlayer struct {
	ID   uint64
	Name string
}

type RemovePlayer struct{ Name string }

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
