package sdk

import (
	"fmt"
	"sync"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// Table is a typed view of one table in the connection's local cache.
//
// Create it with NewTable before subscribing, so no row event is missed.
// The cache only holds rows matched by active subscriptions.
type Table[T any] struct {
	conn   *Connection
	name   string
	decode func(r *bsatn.Reader) T

	mu       sync.Mutex
	onInsert []func(T)
	onDelete []func(T)
}

// NewTable returns a typed view of the named table. decode reads one row and
// reports failures through the reader, like a bindings Table's Decode.
// A row that fails to decode ends the connection, because it means the local
// row type no longer matches the server's schema.
func NewTable[T any](conn *Connection, name string, decode func(r *bsatn.Reader) T) *Table[T] {
	t := &Table[T]{conn: conn, name: name, decode: decode}
	conn.addListener(name, t.dispatch)
	return t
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
func (t *Table[T]) All() ([]T, error) { return DecodeRows(t.conn.cachedRows(t.name), t.decode) }

// Count returns the number of cached rows.
func (t *Table[T]) Count() int { return len(t.conn.cachedRows(t.name)) }

func (t *Table[T]) dispatch(raw []byte, inserted bool) error {
	row, err := decodeRow(raw, t.decode)
	if err != nil {
		return fmt.Errorf("sdk: table %q: %w", t.name, err)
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

func decodeRow[T any](raw []byte, decode func(*bsatn.Reader) T) (T, error) {
	r := bsatn.NewReader(raw)
	row := decode(r)
	r.ExpectEOF()
	if err := r.Err(); err != nil {
		var zero T
		return zero, fmt.Errorf("decode row: %w", err)
	}
	return row, nil
}

// DecodeRows decodes raw rows, such as those returned by Connection.Query.
func DecodeRows[T any](rows [][]byte, decode func(r *bsatn.Reader) T) ([]T, error) {
	out := make([]T, 0, len(rows))
	for i, raw := range rows {
		row, err := decodeRow(raw, decode)
		if err != nil {
			return nil, fmt.Errorf("sdk: row %d: %w", i, err)
		}
		out = append(out, row)
	}
	return out, nil
}
