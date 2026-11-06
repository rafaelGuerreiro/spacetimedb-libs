// Command players connects to the sample "players" module (see ../../../bindings/examples/players),
// mirrors its player table, and calls its reducers.
//
//	go run ./examples/players -host http://localhost:3000 -db players
package main

import (
	"context"
	"flag"
	"fmt"
	"log"
	"os"
	"os/signal"
	"time"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
	"github.com/rafaelGuerreiro/spacetimedb-libs/go/sdk"
)

type Player struct {
	ID       uint64
	Name     string
	JoinedAt bsatn.Timestamp
	Owner    bsatn.Identity
}

type AddPlayer struct{ Name string }

func main() {
	host := flag.String("host", "http://localhost:3000", "SpacetimeDB server URL")
	db := flag.String("db", "players", "database name or identity")
	add := flag.String("add", "", "if set, call add_player with this name, then exit")
	flag.Parse()

	if err := run(*host, *db, *add); err != nil {
		log.Fatal(err)
	}
}

func run(host, db, add string) error {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()

	conn, err := sdk.Connect(ctx, sdk.Options{Host: host, Database: db})
	if err != nil {
		return err
	}
	defer conn.Close()
	fmt.Println("connected as", conn.Identity())

	players, err := sdk.NewTable[Player](conn, "player")
	if err != nil {
		return err
	}
	players.OnInsert(func(p Player) { fmt.Printf("+ player %d %q\n", p.ID, p.Name) })
	players.OnDelete(func(p Player) { fmt.Printf("- player %d %q\n", p.ID, p.Name) })

	if _, err := conn.Subscribe(ctx, "SELECT * FROM player"); err != nil {
		return err
	}

	if add != "" {
		if err := sdk.CallReducer(ctx, conn, "add_player", AddPlayer{Name: add}); err != nil {
			return err
		}
		time.Sleep(100 * time.Millisecond) // let the callback goroutine print
		return nil
	}

	fmt.Println("watching; press Ctrl+C to stop")
	select {
	case <-ctx.Done():
		return nil
	case <-conn.Done():
		return conn.Err()
	}
}
