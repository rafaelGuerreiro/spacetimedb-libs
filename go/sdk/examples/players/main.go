// Command players connects to the sample "players" module (see ../../../bindings/examples/players),
// mirrors its tables and a view, and calls its reducers and a procedure.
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

// Status and Content mirror the module's enum and sum type. Register them the same way,
// in the same variant order.
type Status uint8

type Content interface{ isContent() }

type Text struct{ Body string }
type Emoji struct{ Code uint32 }

func (Text) isContent()  {}
func (Emoji) isContent() {}

var (
	_ = bsatn.RegisterEnum[Status]("Online", "Away")
	_ = bsatn.RegisterSum[Content](bsatn.Variant[Text]("Text"), bsatn.Variant[Emoji]("Emoji"))
)

type Player struct {
	ID       uint64
	Name     string
	JoinedAt bsatn.Timestamp
	Owner    bsatn.Identity
	Status   Status
}

type Message struct {
	ID     uint64
	Author uint64
	Body   Content
}

type AddPlayer struct{ Name string }

type Say struct {
	Author uint64
	Body   Content
}

func main() {
	host := flag.String("host", "http://localhost:3000", "SpacetimeDB server URL")
	db := flag.String("db", "players", "database name or identity")
	add := flag.String("add", "", "if set, add a player with this name, say hello as them, then exit")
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

	messages, err := sdk.NewTable[Message](conn, "message")
	if err != nil {
		return err
	}
	messages.OnInsert(func(m Message) { fmt.Printf("+ message %d from %d: %+v\n", m.ID, m.Author, m.Body) })

	// A view is subscribed to like a table. This one holds only the players this client added.
	mine, err := sdk.NewTable[Player](conn, "my_players")
	if err != nil {
		return err
	}
	mine.OnInsert(func(p Player) { fmt.Printf("+ mine: %q\n", p.Name) })

	if _, err := conn.Subscribe(ctx, "SELECT * FROM player", "SELECT * FROM message", "SELECT * FROM my_players"); err != nil {
		return err
	}

	if add != "" {
		return addAndGreet(ctx, conn, add)
	}

	fmt.Println("watching; press Ctrl+C to stop")
	select {
	case <-ctx.Done():
		return nil
	case <-conn.Done():
		return conn.Err()
	}
}

func addAndGreet(ctx context.Context, conn *sdk.Connection, name string) error {
	if err := sdk.CallReducer(ctx, conn, "add_player", AddPlayer{Name: name}); err != nil {
		return err
	}
	found, err := sdk.Query[Player](ctx, conn, "player", fmt.Sprintf("SELECT * FROM player WHERE name = '%s'", name))
	if err != nil || len(found) != 1 {
		return fmt.Errorf("find player %q: %d rows, %v", name, len(found), err)
	}
	if err := sdk.CallReducer(ctx, conn, "say", Say{Author: found[0].ID, Body: Text{Body: "hello"}}); err != nil {
		return err
	}

	// A procedure returns a value.
	count, err := sdk.CallProcedure[struct{}, uint64](ctx, conn, "count_players", struct{}{})
	if err != nil {
		return err
	}
	fmt.Println("players on the server:", count)

	time.Sleep(200 * time.Millisecond) // let the callback goroutine print
	return nil
}
