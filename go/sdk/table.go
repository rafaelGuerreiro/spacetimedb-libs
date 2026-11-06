package sdk

import (
	"fmt"
	"reflect"
	"sync"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// Table is a typed view of one table in the connection's local cache.
//
// Row type T is a struct whose exported fields are the table's columns in order,
// the same mapping bindings.NewTable uses on the server:
//
//	type Player struct {
//		ID   uint64
//		Name string
//	}
//	players, err := sdk.NewTable[Player](conn, "player")
//
// Create it before subscribing, so no row event is missed. The cache only holds
// rows matched by active subscriptions.
type Table[T any] struct {
	conn *Connection
	name string

	mu       sync.Mutex
	onInsert []func(T)
	onDelete []func(T)
}

// NewTable returns a typed view of the named table. It fails if T can't be encoded as BSATN.
// A row that later fails to decode ends the connection, because it means T no longer
// matches the server's schema.
func NewTable[T any](conn *Connection, name string) (*Table[T], error) {
	if err := bsatn.CheckType(reflect.TypeFor[T]()); err != nil {
		return nil, fmt.Errorf("sdk: table %q: %w", name, err)
	}
	t := &Table[T]{conn: conn, name: name}
	conn.addListener(name, t.dispatch)
	return t, nil
}

// Name returns the table name.
func (t *Table[T]) Name() string { return t.name }

// OnInsert registers fn to run whenever a row enters the cache.
func (t *Table[T]) OnInsert(fn func(row T)) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.onInsert = append(t.onInsert, fn)
}

// OnDelete registers fn to run whenever a row leaves the cache.
// A row update arrives as a delete of the old row followed by an insert of the new one.
func (t *Table[T]) OnDelete(fn func(row T)) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.onDelete = append(t.onDelete, fn)
}

// All returns the cached rows in no particular order.
func (t *Table[T]) All() ([]T, error) { return DecodeRows[T](t.conn.cachedRows(t.name)) }

// Count returns the number of cached rows.
func (t *Table[T]) Count() int { return len(t.conn.cachedRows(t.name)) }

func (t *Table[T]) dispatch(raw []byte, inserted bool) error {
	row, err := bsatn.Unmarshal[T](raw)
	if err != nil {
		return fmt.Errorf("sdk: table %q: decode row: %w", t.name, err)
	}
	t.mu.Lock()
	handlers := append([]func(T){}, t.onDelete...)
	if inserted {
		handlers = append([]func(T){}, t.onInsert...)
	}
	t.mu.Unlock()
	for _, fn := range handlers {
		fn(row)
	}
	return nil
}

// DecodeRows decodes raw rows, such as those returned by Connection.Query.
func DecodeRows[T any](rows [][]byte) ([]T, error) {
	out := make([]T, 0, len(rows))
	for i, raw := range rows {
		row, err := bsatn.Unmarshal[T](raw)
		if err != nil {
			return nil, fmt.Errorf("sdk: row %d: %w", i, err)
		}
		out = append(out, row)
	}
	return out, nil
}
