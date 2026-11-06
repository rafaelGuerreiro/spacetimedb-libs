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

// Player mirrors the columns of the "player" table.
type Player struct {
	ID       uint64
	Name     string
	JoinedAt bsatn.Timestamp
	Owner    bsatn.Identity
}

var players = bindings.NewTable(bindings.TableDef[Player]{
	Name:       "player",
	Access:     bindings.Public,
	PrimaryKey: "id",
	AutoInc:    "id",
	SetAutoInc: func(p *Player, r *bsatn.Reader) { p.ID = r.U64() },
	Indexes:    []bindings.IndexDef{{Columns: []string{"name"}, Unique: true}},
	Columns: []bindings.Field{
		bindings.Col("id", bindings.U64),
		bindings.Col("name", bindings.String),
		bindings.Col("joined_at", bindings.TimestampType),
		bindings.Col("owner", bindings.IdentityType),
	},
	Encode: func(w *bsatn.Writer, p Player) {
		w.U64(p.ID)
		w.String(p.Name)
		w.Timestamp(p.JoinedAt)
		w.Identity(p.Owner)
	},
	Decode: func(r *bsatn.Reader) Player {
		return Player{ID: r.U64(), Name: r.String(), JoinedAt: r.Timestamp(), Owner: r.Identity()}
	},
})

var (
	playersByID   = bindings.NewIndex(players, []string{"id"}, func(w *bsatn.Writer, id uint64) { w.U64(id) })
	playersByName = bindings.NewIndex(players, []string{"name"}, func(w *bsatn.Writer, name string) { w.String(name) })
)

// Tick is a scheduled-table row: the host runs the "tick" reducer when ScheduledAt is due.
type Tick struct {
	ScheduledID uint64
	ScheduledAt bsatn.ScheduleAt
}

var ticks = bindings.NewTable(bindings.TableDef[Tick]{
	Name:       "tick_schedule",
	PrimaryKey: "scheduled_id",
	AutoInc:    "scheduled_id",
	SetAutoInc: func(t *Tick, r *bsatn.Reader) { t.ScheduledID = r.U64() },
	Schedule:   &bindings.Schedule{Reducer: "tick", AtColumn: "scheduled_at"},
	Columns: []bindings.Field{
		bindings.Col("scheduled_id", bindings.U64),
		bindings.Col("scheduled_at", bindings.ScheduleAtType),
	},
	Encode: func(w *bsatn.Writer, t Tick) {
		w.U64(t.ScheduledID)
		w.ScheduleAt(t.ScheduledAt)
	},
	Decode: func(r *bsatn.Reader) Tick {
		return Tick{ScheduledID: r.U64(), ScheduledAt: r.ScheduleAt()}
	},
})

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

	bindings.Reducer("add_player", []bindings.Field{bindings.Col("name", bindings.String)},
		func(r *bsatn.Reader) string { return r.String() },
		func(ctx *bindings.ReducerContext, name string) error {
			if name == "" {
				return errors.New("name must not be empty")
			}
			p, err := players.Insert(Player{Name: name, JoinedAt: ctx.Timestamp, Owner: ctx.Sender})
			if err != nil {
				return err
			}
			bindings.Logf(bindings.LogInfo, "added player %d (%s)", p.ID, p.Name)
			return nil
		})

	type renameArgs struct {
		ID   uint64
		Name string
	}
	bindings.Reducer("rename_player",
		[]bindings.Field{bindings.Col("id", bindings.U64), bindings.Col("name", bindings.String)},
		func(r *bsatn.Reader) renameArgs { return renameArgs{ID: r.U64(), Name: r.String()} },
		func(_ *bindings.ReducerContext, a renameArgs) error {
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

	bindings.Reducer("remove_player", []bindings.Field{bindings.Col("name", bindings.String)},
		func(r *bsatn.Reader) string { return r.String() },
		func(_ *bindings.ReducerContext, name string) error {
			n, err := playersByName.Delete(name)
			if err != nil {
				return err
			}
			if n == 0 {
				return fmt.Errorf("no player named %q", name)
			}
			return nil
		})

	bindings.PrivateReducer("tick", []bindings.Field{bindings.Col("row", ticks.RowType())},
		func(r *bsatn.Reader) Tick { return ticks.DecodeRow(r) },
		func(ctx *bindings.ReducerContext, t Tick) error {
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
