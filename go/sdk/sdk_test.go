package sdk

import (
	"bytes"
	"compress/gzip"
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

const testTimeout = 5 * time.Second

type player struct {
	ID   uint64
	Name string
}

func newPlayers(t *testing.T, conn *Connection) *Table[player] {
	t.Helper()
	players, err := NewTable[player](conn, "player")
	if err != nil {
		t.Fatal(err)
	}
	return players
}

func encodePlayer(p player) []byte {
	w := bsatn.NewWriter(16)
	w.U64(p.ID)
	w.String(p.Name)
	return w.Bytes()
}

// --- scripted server -------------------------------------------------------

type serverConn struct {
	t  *testing.T
	ws *websocket.Conn
}

// send writes an uncompressed server message.
func (s *serverConn) send(body []byte) {
	s.t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), testTimeout)
	defer cancel()
	if err := s.ws.Write(ctx, websocket.MessageBinary, append([]byte{compressionNone}, body...)); err != nil {
		s.t.Errorf("server write: %v", err)
	}
}

// recv reads one client message and returns its tag, request id and remaining payload.
func (s *serverConn) recv() (tag uint8, requestID uint32, r *bsatn.Reader) {
	s.t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), testTimeout)
	defer cancel()
	_, data, err := s.ws.Read(ctx)
	if err != nil {
		s.t.Errorf("server read: %v", err)
		return 0, 0, bsatn.NewReader(nil)
	}
	r = bsatn.NewReader(data)
	return r.Tag(), r.U32(), r
}

// waitClose blocks until the client goes away. That is the normal end of a script,
// so unlike recv it doesn't treat a read error as a failure.
func (s *serverConn) waitClose() {
	ctx, cancel := context.WithTimeout(context.Background(), testTimeout)
	defer cancel()
	for {
		if _, _, err := s.ws.Read(ctx); err != nil {
			return
		}
	}
}

type handshake struct {
	authorization string
	subprotocol   string
	query         string
	path          string
}

// startServer runs script on every accepted connection, after sending InitialConnection.
func startServer(t *testing.T, script func(s *serverConn)) (*httptest.Server, *handshake) {
	t.Helper()
	hs := &handshake{}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		hs.authorization = req.Header.Get("Authorization")
		hs.query = req.URL.RawQuery
		hs.path = req.URL.Path
		ws, err := websocket.Accept(w, req, &websocket.AcceptOptions{Subprotocols: []string{subprotocol}})
		if err != nil {
			t.Errorf("accept: %v", err)
			return
		}
		hs.subprotocol = ws.Subprotocol()
		defer ws.CloseNow()
		s := &serverConn{t: t, ws: ws}
		w2 := bsatn.NewWriter(64)
		w2.Tag(serverInitialConnection)
		w2.Identity(bsatn.Identity{1})
		w2.ConnectionID(bsatn.ConnectionID{2})
		w2.String("token-123")
		s.send(w2.Bytes())
		script(s)
	}))
	t.Cleanup(srv.Close)
	return srv, hs
}

func connect(t *testing.T, srv *httptest.Server, token string) *Connection {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), testTimeout)
	defer cancel()
	conn, err := Connect(ctx, Options{Host: srv.URL, Database: "game", Token: token})
	if err != nil {
		t.Fatalf("Connect: %v", err)
	}
	t.Cleanup(func() { _ = conn.Close() })
	return conn
}

// --- message builders ------------------------------------------------------

func rowList(rows ...[]byte) []byte {
	w := bsatn.NewWriter(64)
	w.Tag(rowSizeOffsets)
	w.ArrayLen(len(rows))
	var data []byte
	for _, row := range rows {
		w.U64(uint64(len(data)))
		data = append(data, row...)
	}
	w.ByteSlice(data)
	return w.Bytes()
}

func queryRowsBody(table string, rows ...[]byte) []byte {
	w := bsatn.NewWriter(64)
	w.ArrayLen(1)
	w.String(table)
	w.Raw(rowList(rows...))
	return w.Bytes()
}

func subscribeApplied(requestID, querySet uint32, table string, rows ...[]byte) []byte {
	w := bsatn.NewWriter(64)
	w.Tag(serverSubscribeApplied)
	w.U32(requestID)
	w.U32(querySet)
	w.Raw(queryRowsBody(table, rows...))
	return w.Bytes()
}

func transactionBody(table string, inserts, deletes [][]byte) []byte {
	w := bsatn.NewWriter(64)
	w.ArrayLen(1) // query sets
	w.U32(1)
	w.ArrayLen(1) // tables
	w.String(table)
	w.ArrayLen(1) // row variants
	w.Tag(tableRowsPersistent)
	w.Raw(rowList(inserts...))
	w.Raw(rowList(deletes...))
	return w.Bytes()
}

func transactionUpdate(table string, inserts, deletes [][]byte) []byte {
	w := bsatn.NewWriter(64)
	w.Tag(serverTransactionUpdate)
	w.Raw(transactionBody(table, inserts, deletes))
	return w.Bytes()
}

func reducerResultOK(requestID uint32, table string, inserts, deletes [][]byte) []byte {
	w := bsatn.NewWriter(64)
	w.Tag(serverReducerResult)
	w.U32(requestID)
	w.Timestamp(0)
	w.Tag(reducerOutcomeOk)
	w.ByteSlice(nil)
	w.Raw(transactionBody(table, inserts, deletes))
	return w.Bytes()
}

func reducerResultErr(requestID uint32, message string) []byte {
	payload := bsatn.NewWriter(16)
	payload.String(message)
	w := bsatn.NewWriter(64)
	w.Tag(serverReducerResult)
	w.U32(requestID)
	w.Timestamp(0)
	w.Tag(reducerOutcomeErr)
	w.ByteSlice(payload.Bytes())
	return w.Bytes()
}

func reducerResultInternal(requestID uint32, message string) []byte {
	w := bsatn.NewWriter(64)
	w.Tag(serverReducerResult)
	w.U32(requestID)
	w.Timestamp(0)
	w.Tag(reducerOutcomeInternalError)
	w.String(message)
	return w.Bytes()
}

func waitFor[T any](t *testing.T, ch <-chan T, what string) T {
	t.Helper()
	select {
	case v := <-ch:
		return v
	case <-time.After(testTimeout):
		t.Fatalf("timed out waiting for %s", what)
		panic("unreachable")
	}
}

// --- tests -----------------------------------------------------------------

func TestConnectSendsAuthAndProtocolAndExposesIdentity(t *testing.T) {
	srv, hs := startServer(t, func(s *serverConn) { s.waitClose() })
	conn := connect(t, srv, "my-token")

	if hs.authorization != "Bearer my-token" {
		t.Errorf("Authorization = %q", hs.authorization)
	}
	if hs.subprotocol != subprotocol {
		t.Errorf("subprotocol = %q, want %q", hs.subprotocol, subprotocol)
	}
	if hs.path != "/v1/database/game/subscribe" || hs.query != "compression=None" {
		t.Errorf("url = %s?%s", hs.path, hs.query)
	}
	if conn.Identity() != (bsatn.Identity{1}) || conn.ConnectionID() != (bsatn.ConnectionID{2}) || conn.Token() != "token-123" {
		t.Errorf("handshake state wrong: %v %v %q", conn.Identity(), conn.ConnectionID(), conn.Token())
	}
}

func TestConnectWithoutTokenSendsNoAuthorization(t *testing.T) {
	srv, hs := startServer(t, func(s *serverConn) { s.waitClose() })
	connect(t, srv, "")
	if hs.authorization != "" {
		t.Fatalf("Authorization = %q, want none", hs.authorization)
	}
}

func TestSubscribePopulatesCacheAndFiresOnInsert(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		tag, id, r := s.recv()
		if tag != clientSubscribe {
			t.Errorf("client tag = %d, want Subscribe", tag)
		}
		querySet := r.U32()
		if n := r.ArrayLen(); n != 1 || r.String() != "SELECT * FROM player" {
			t.Errorf("subscribe query wrong")
		}
		s.send(subscribeApplied(id, querySet, "player", encodePlayer(player{1, "ann"}), encodePlayer(player{2, "bo"})))
		s.waitClose()
	})
	conn := connect(t, srv, "")
	players := newPlayers(t, conn)
	inserted := make(chan player, 4)
	players.OnInsert(func(p player) { inserted <- p })

	if _, err := conn.Subscribe(context.Background(), "SELECT * FROM player"); err != nil {
		t.Fatal(err)
	}
	got := map[string]bool{waitFor(t, inserted, "first insert").Name: true, waitFor(t, inserted, "second insert").Name: true}
	if !got["ann"] || !got["bo"] {
		t.Fatalf("OnInsert saw %v", got)
	}
	rows, err := players.All()
	if err != nil || len(rows) != 2 || players.Count() != 2 {
		t.Fatalf("All() = %v, %v; Count() = %d", rows, err, players.Count())
	}
}

func TestTransactionUpdateDeliversDeletesAndInserts(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, r := s.recv()
		s.send(subscribeApplied(id, r.U32(), "player", encodePlayer(player{1, "ann"})))
		s.send(transactionUpdate("player", [][]byte{encodePlayer(player{1, "anna"})}, [][]byte{encodePlayer(player{1, "ann"})}))
		s.waitClose()
	})
	conn := connect(t, srv, "")
	players := newPlayers(t, conn)
	events := make(chan string, 8)
	players.OnInsert(func(p player) { events <- "insert " + p.Name })
	players.OnDelete(func(p player) { events <- "delete " + p.Name })

	if _, err := conn.Subscribe(context.Background(), "SELECT * FROM player"); err != nil {
		t.Fatal(err)
	}
	var seq []string
	for i := 0; i < 3; i++ {
		seq = append(seq, waitFor(t, events, "event"))
	}
	if strings.Join(seq, ",") != "insert ann,delete ann,insert anna" {
		t.Fatalf("events = %v", seq)
	}
	rows, _ := players.All()
	if len(rows) != 1 || rows[0].Name != "anna" {
		t.Fatalf("cache = %v", rows)
	}
}

func TestOverlappingSubscriptionsAreReferenceCounted(t *testing.T) {
	row := encodePlayer(player{1, "ann"})
	srv, _ := startServer(t, func(s *serverConn) {
		for i := 0; i < 2; i++ {
			_, id, r := s.recv()
			s.send(subscribeApplied(id, r.U32(), "player", row))
		}
		s.send(transactionUpdate("player", nil, [][]byte{row})) // first delete: still covered
		s.send(transactionUpdate("player", nil, [][]byte{row})) // second delete: gone
		s.waitClose()
	})
	conn := connect(t, srv, "")
	players := newPlayers(t, conn)
	var inserts, deletes int
	deleted := make(chan struct{}, 2)
	players.OnInsert(func(player) { inserts++ })
	players.OnDelete(func(player) { deletes++; deleted <- struct{}{} })

	for i := 0; i < 2; i++ {
		if _, err := conn.Subscribe(context.Background(), "SELECT * FROM player"); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, deleted, "final delete")
	if inserts != 1 || deletes != 1 || players.Count() != 0 {
		t.Fatalf("inserts = %d, deletes = %d, count = %d; want 1, 1, 0", inserts, deletes, players.Count())
	}
}

func TestCallReducerOutcomes(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, _ := s.recv()
		s.send(reducerResultOK(id, "player", [][]byte{encodePlayer(player{9, "zed"})}, nil))
		_, id, _ = s.recv()
		s.send(reducerResultErr(id, "name taken"))
		_, id, _ = s.recv()
		s.send(reducerResultInternal(id, "wasm trapped"))
		s.waitClose()
	})
	conn := connect(t, srv, "")
	players := newPlayers(t, conn)

	if err := conn.CallReducerRaw(context.Background(), "add_player", nil); err != nil {
		t.Fatalf("ok reducer: %v", err)
	}
	if players.Count() != 1 {
		t.Fatal("cache should include rows from the reducer's transaction before CallReducer returns")
	}

	var rerr *ReducerError
	err := conn.CallReducerRaw(context.Background(), "add_player", nil)
	if !errors.As(err, &rerr) || rerr.Message != "name taken" || rerr.Internal {
		t.Fatalf("err = %v, want a ReducerError with the module's message", err)
	}
	err = conn.CallReducerRaw(context.Background(), "add_player", nil)
	if !errors.As(err, &rerr) || rerr.Message != "wasm trapped" || !rerr.Internal {
		t.Fatalf("err = %v, want an internal ReducerError", err)
	}
}

func TestCallReducerSendsNameAndArguments(t *testing.T) {
	type call struct {
		name string
		args []byte
	}
	got := make(chan call, 1)
	srv, _ := startServer(t, func(s *serverConn) {
		tag, id, r := s.recv()
		if tag != clientCallReducer {
			t.Errorf("tag = %d", tag)
		}
		r.U8() // flags
		got <- call{name: r.String(), args: append([]byte(nil), r.ByteSlice()...)}
		w := bsatn.NewWriter(16)
		w.Tag(serverReducerResult)
		w.U32(id)
		w.Timestamp(0)
		w.Tag(reducerOutcomeOkEmpty)
		s.send(w.Bytes())
		s.waitClose()
	})
	conn := connect(t, srv, "")
	if err := conn.CallReducerRaw(context.Background(), "rename", []byte{1, 2, 3}); err != nil {
		t.Fatal(err)
	}
	c := waitFor(t, got, "reducer call")
	if c.name != "rename" || !bytes.Equal(c.args, []byte{1, 2, 3}) {
		t.Fatalf("call = %+v", c)
	}
}

func TestSubscribeReportsServerRejection(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, r := s.recv()
		querySet := r.U32()
		w := bsatn.NewWriter(32)
		w.Tag(serverSubscriptionError)
		w.Some()
		w.U32(id)
		w.U32(querySet)
		w.String("no such table `nope`")
		s.send(w.Bytes())
		s.waitClose()
	})
	conn := connect(t, srv, "")
	_, err := conn.Subscribe(context.Background(), "SELECT * FROM nope")
	var serr *SubscriptionError
	if !errors.As(err, &serr) || !strings.Contains(serr.Message, "no such table") {
		t.Fatalf("err = %v, want SubscriptionError", err)
	}
}

func TestSubscribeRequiresQueries(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) { s.waitClose() })
	conn := connect(t, srv, "")
	if _, err := conn.Subscribe(context.Background()); err == nil {
		t.Fatal("expected an error for zero queries")
	}
}

func TestQueryReturnsRowsAndErrors(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, r := s.recv()
		if r.String() != "SELECT * FROM player" {
			t.Error("query text not forwarded")
		}
		w := bsatn.NewWriter(64)
		w.Tag(serverOneOffQueryResult)
		w.U32(id)
		w.Tag(0)
		w.Raw(queryRowsBody("player", encodePlayer(player{5, "eve"})))
		s.send(w.Bytes())

		_, id, _ = s.recv()
		w = bsatn.NewWriter(64)
		w.Tag(serverOneOffQueryResult)
		w.U32(id)
		w.Tag(1)
		w.String("syntax error")
		s.send(w.Bytes())
		s.waitClose()
	})
	conn := connect(t, srv, "")
	got, err := Query[player](context.Background(), conn, "player", "SELECT * FROM player")
	if err != nil || len(got) != 1 || got[0].Name != "eve" {
		t.Fatalf("rows = %v, %v", got, err)
	}
	if _, err := conn.QueryRaw(context.Background(), "bad"); err == nil || !strings.Contains(err.Error(), "syntax error") {
		t.Fatalf("err = %v, want syntax error", err)
	}
}

func TestRequestHonorsContextCancellation(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) { s.recv(); s.waitClose() })
	conn := connect(t, srv, "")
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	err := conn.CallReducerRaw(ctx, "never_answered", nil)
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("err = %v, want DeadlineExceeded", err)
	}
}

func TestServerDisconnectFailsPendingAndFutureCalls(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		s.recv()
		s.ws.CloseNow()
	})
	conn := connect(t, srv, "")
	err := conn.CallReducerRaw(context.Background(), "x", nil)
	if !errors.Is(err, ErrClosed) {
		t.Fatalf("err = %v, want ErrClosed", err)
	}
	waitFor(t, conn.Done(), "Done")
	if conn.Err() == nil {
		t.Fatal("Err() should explain an unexpected disconnect")
	}
	if err := conn.CallReducerRaw(context.Background(), "y", nil); !errors.Is(err, ErrClosed) {
		t.Fatalf("later call err = %v, want ErrClosed", err)
	}
}

func TestCloseIsCleanAndIdempotent(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) { s.waitClose() })
	conn := connect(t, srv, "")
	if err := conn.Close(); err != nil {
		t.Fatalf("Close: %v", err)
	}
	if conn.Err() != nil {
		t.Fatalf("Err() = %v after a clean close", conn.Err())
	}
	if err := conn.Close(); err != nil {
		t.Fatalf("second Close: %v", err)
	}
}

func TestRowDecodeFailureEndsConnection(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, r := s.recv()
		s.send(subscribeApplied(id, r.U32(), "player", []byte{1, 2, 3})) // too short for a player
		s.waitClose()
	})
	conn := connect(t, srv, "")
	newPlayers(t, conn)
	if _, err := conn.Subscribe(context.Background(), "SELECT * FROM player"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, conn.Done(), "Done after a bad row")
	if err := conn.Err(); err == nil || !strings.Contains(err.Error(), `table "player"`) {
		t.Fatalf("Err() = %v, want a decode error naming the table", err)
	}
}

func TestDeleteOfUnknownRowEndsConnection(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		s.send(transactionUpdate("player", nil, [][]byte{encodePlayer(player{1, "ghost"})}))
		s.waitClose()
	})
	conn := connect(t, srv, "")
	waitFor(t, conn.Done(), "Done after an inconsistent delete")
	if conn.Err() == nil {
		t.Fatal("expected an error")
	}
}

func TestSubscribeURL(t *testing.T) {
	tests := []struct {
		host, db, want string
		wantErr        bool
	}{
		{"http://localhost:3000", "game", "ws://localhost:3000/v1/database/game/subscribe?compression=None", false},
		{"https://example.com/", "game", "wss://example.com/v1/database/game/subscribe?compression=None", false},
		{"ws://h:1/base/", "a b", "ws://h:1/base/v1/database/a%20b/subscribe?compression=None", false},
		{"ftp://h", "game", "", true},
		{"localhost:3000", "game", "", true},
		{"http://h", "", "", true},
	}
	for _, tc := range tests {
		got, err := subscribeURL(tc.host, tc.db)
		if (err != nil) != tc.wantErr || got != tc.want {
			t.Errorf("subscribeURL(%q, %q) = %q, %v; want %q (err %v)", tc.host, tc.db, got, err, tc.want, tc.wantErr)
		}
	}
}

func TestConnectFailsWhenServerIsUnreachable(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), testTimeout)
	defer cancel()
	if _, err := Connect(ctx, Options{Host: "http://127.0.0.1:1", Database: "game"}); err == nil {
		t.Fatal("expected a connection error")
	}
}

func TestDecompress(t *testing.T) {
	var gz bytes.Buffer
	zw := gzip.NewWriter(&gz)
	zw.Write([]byte("hello"))
	zw.Close()

	if got, err := decompress(append([]byte{compressionNone}, "hi"...)); err != nil || string(got) != "hi" {
		t.Fatalf("none: %q, %v", got, err)
	}
	if got, err := decompress(append([]byte{compressionGzip}, gz.Bytes()...)); err != nil || string(got) != "hello" {
		t.Fatalf("gzip: %q, %v", got, err)
	}
	if _, err := decompress([]byte{compressionBrotli, 1}); !errors.Is(err, errUnsupportedCompression) {
		t.Fatalf("brotli err = %v", err)
	}
	if _, err := decompress([]byte{99}); !errors.Is(err, errUnsupportedCompression) {
		t.Fatalf("unknown err = %v", err)
	}
	if _, err := decompress(nil); err == nil {
		t.Fatal("empty message should fail")
	}
}

func TestSplitRows(t *testing.T) {
	rows, err := splitRows(2, nil, []byte{1, 2, 3, 4})
	if err != nil || len(rows) != 2 || !bytes.Equal(rows[1], []byte{3, 4}) {
		t.Fatalf("fixed: %v, %v", rows, err)
	}
	rows, err = splitRows(0, []uint64{0, 1}, []byte{9, 8, 7})
	if err != nil || len(rows) != 2 || !bytes.Equal(rows[0], []byte{9}) || !bytes.Equal(rows[1], []byte{8, 7}) {
		t.Fatalf("offsets: %v, %v", rows, err)
	}
	if rows, err := splitRows(0, nil, nil); err != nil || rows != nil {
		t.Fatalf("empty: %v, %v", rows, err)
	}
	bad := []struct {
		name    string
		fixed   uint16
		offsets []uint64
		data    []byte
	}{
		{"ragged fixed rows", 2, nil, []byte{1, 2, 3}},
		{"data with zero row size", 0, nil, []byte{1}},
		{"offset past data", 0, []uint64{0, 9}, []byte{1}},
		{"offsets out of order", 0, []uint64{2, 1}, []byte{1, 2, 3}},
	}
	for _, tc := range bad {
		if _, err := splitRows(tc.fixed, tc.offsets, tc.data); err == nil {
			t.Errorf("%s: expected an error", tc.name)
		}
	}
}

func TestDecodeServerMessageRejectsUnknownAndTruncated(t *testing.T) {
	if _, err := decodeServerMessage([]byte{compressionNone, 200}); err == nil {
		t.Error("unknown tag should fail")
	}
	if _, err := decodeServerMessage([]byte{compressionNone, serverSubscribeApplied, 1}); err == nil {
		t.Error("truncated message should fail")
	}
	if _, err := decodeServerMessage(append([]byte{compressionNone}, append(reducerResultErr(1, "x"), 0)...)); err == nil {
		t.Error("trailing bytes should fail")
	}
}

func TestEncodeCallReducerLayout(t *testing.T) {
	got := encodeCallReducer(7, "go", []byte{0xaa})
	want := []byte{
		clientCallReducer,
		7, 0, 0, 0, // request id
		0,                    // flags
		2, 0, 0, 0, 'g', 'o', // reducer name
		1, 0, 0, 0, 0xaa, // args
	}
	if !bytes.Equal(got, want) {
		t.Fatalf("got % x, want % x", got, want)
	}
}

func TestDecodeReducerMessageFallsBackToHex(t *testing.T) {
	if got := decodeReducerMessage([]byte{0xff, 0xff}); got != "ffff" {
		t.Fatalf("got %q, want hex of the raw bytes", got)
	}
}

type renameArgs struct {
	ID   uint64
	Name string
}

func TestCallReducerEncodesStructArguments(t *testing.T) {
	got := make(chan renameArgs, 1)
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, r := s.recv()
		r.U8() // flags
		if name := r.String(); name != "rename_player" {
			t.Errorf("reducer = %q", name)
		}
		args, err := bsatn.Unmarshal[renameArgs](r.ByteSlice())
		if err != nil {
			t.Errorf("decode args: %v", err)
		}
		got <- args
		w := bsatn.NewWriter(16)
		w.Tag(serverReducerResult)
		w.U32(id)
		w.Timestamp(0)
		w.Tag(reducerOutcomeOkEmpty)
		s.send(w.Bytes())
		s.waitClose()
	})
	conn := connect(t, srv, "")
	if err := CallReducer(context.Background(), conn, "rename_player", renameArgs{ID: 3, Name: "zed"}); err != nil {
		t.Fatal(err)
	}
	if a := waitFor(t, got, "reducer args"); a != (renameArgs{ID: 3, Name: "zed"}) {
		t.Fatalf("args = %+v", a)
	}
}

func TestCallReducerRejectsUnencodableArguments(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) { s.waitClose() })
	conn := connect(t, srv, "")
	type bad struct{ N int }
	if err := CallReducer(context.Background(), conn, "x", bad{}); err == nil {
		t.Fatal("expected an encode error for int")
	}
}

func TestNewTableRejectsUnsupportedRowType(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) { s.waitClose() })
	conn := connect(t, srv, "")
	type bad struct{ M map[string]int }
	if _, err := NewTable[bad](conn, "bad"); err == nil {
		t.Fatal("expected an error for a map column")
	}
}

func procedureResult(requestID uint32, returned []byte) []byte {
	w := bsatn.NewWriter(32)
	w.Tag(serverProcedureResult)
	w.Tag(procedureReturned)
	w.ByteSlice(returned)
	w.Timestamp(0)
	w.TimeDuration(0)
	w.U32(requestID) // the request id comes last in ProcedureResult
	return w.Bytes()
}

func procedureFailure(requestID uint32, message string) []byte {
	w := bsatn.NewWriter(32)
	w.Tag(serverProcedureResult)
	w.Tag(procedureInternalError)
	w.String(message)
	w.Timestamp(0)
	w.TimeDuration(0)
	w.U32(requestID)
	return w.Bytes()
}

type countArgs struct{ Min uint64 }

func TestCallProcedureEncodesArgumentsAndDecodesResult(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		tag, id, r := s.recv()
		if tag != clientCallProcedure {
			t.Errorf("tag = %d, want CallProcedure", tag)
		}
		r.U8() // flags
		if name := r.String(); name != "count_players" {
			t.Errorf("procedure = %q", name)
		}
		args, err := bsatn.Unmarshal[countArgs](r.ByteSlice())
		if err != nil || args.Min != 5 {
			t.Errorf("args = %+v, %v", args, err)
		}
		s.send(procedureResult(id, []byte{9, 0, 0, 0, 0, 0, 0, 0}))
		s.waitClose()
	})
	conn := connect(t, srv, "")
	got, err := CallProcedure[countArgs, uint64](context.Background(), conn, "count_players", countArgs{Min: 5})
	if err != nil || got != 9 {
		t.Fatalf("got %d, %v; want 9", got, err)
	}
}

func TestCallProcedureReportsInternalErrorsAndBadResults(t *testing.T) {
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, _ := s.recv()
		s.send(procedureFailure(id, "module trapped"))
		_, id, _ = s.recv()
		s.send(procedureResult(id, []byte{1})) // too short for a u64
		s.waitClose()
	})
	conn := connect(t, srv, "")

	_, err := CallProcedure[struct{}, uint64](context.Background(), conn, "p", struct{}{})
	var perr *ProcedureError
	if !errors.As(err, &perr) || perr.Message != "module trapped" || perr.Procedure != "p" {
		t.Fatalf("err = %v, want a ProcedureError", err)
	}
	if _, err := CallProcedure[struct{}, uint64](context.Background(), conn, "p", struct{}{}); err == nil {
		t.Fatal("a result that doesn't match Ret must fail to decode")
	}
}

type mood uint8

type note interface{ isNote() }
type shout struct{ Text string }
type whisper struct{ Text string }

func (shout) isNote()   {}
func (whisper) isNote() {}

var (
	_ = bsatn.RegisterEnum[mood]("Calm", "Angry")
	_ = bsatn.RegisterSum[note](bsatn.Variant[shout]("Shout"), bsatn.Variant[whisper]("Whisper"))
)

type moodNote struct {
	ID   uint64
	Mood mood
	Note note
}

func TestTableDecodesEnumsAndSumsFromServer(t *testing.T) {
	row, err := bsatn.Marshal(moodNote{ID: 1, Mood: 1, Note: whisper{Text: "psst"}})
	if err != nil {
		t.Fatal(err)
	}
	srv, _ := startServer(t, func(s *serverConn) {
		_, id, r := s.recv()
		s.send(subscribeApplied(id, r.U32(), "note", row))
		s.waitClose()
	})
	conn := connect(t, srv, "")
	notes, err := NewTable[moodNote](conn, "note")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.Subscribe(context.Background(), "SELECT * FROM note"); err != nil {
		t.Fatal(err)
	}
	rows, err := notes.All()
	if err != nil || len(rows) != 1 || rows[0].Mood != 1 || rows[0].Note != (whisper{Text: "psst"}) {
		t.Fatalf("rows = %+v, %v", rows, err)
	}
}
