package sdk

import (
	"context"
	"errors"
	"fmt"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// ReducerError is returned when a reducer ran and failed, or the host failed to run it.
type ReducerError struct {
	Reducer string
	// Message is the error the reducer returned, or the host's description of an internal failure.
	Message string
	// Internal is true when the host failed to run the reducer, rather than the reducer returning an error.
	Internal bool
}

// Error implements error.
func (e *ReducerError) Error() string {
	if e.Internal {
		return fmt.Sprintf("sdk: reducer %q failed internally: %s", e.Reducer, e.Message)
	}
	return fmt.Sprintf("sdk: reducer %q failed: %s", e.Reducer, e.Message)
}

// SubscriptionError is returned when the server rejects or drops a subscription.
type SubscriptionError struct{ Message string }

// Error implements error.
func (e *SubscriptionError) Error() string { return "sdk: subscription error: " + e.Message }

// CallReducer invokes a reducer and waits for the outcome. Args is a struct whose
// exported fields are the reducer's parameters in order, like the Args type given
// to bindings.Reducer on the server. Use struct{}{} for a reducer without parameters.
// The cache already reflects the reducer's table changes when it returns.
//
//	err := sdk.CallReducer(ctx, conn, "add_player", AddPlayer{Name: "alice"})
//
// A reducer that ran and failed returns a *ReducerError.
func CallReducer[Args any](ctx context.Context, c *Connection, name string, args Args) error {
	encoded, err := bsatn.Marshal(args)
	if err != nil {
		return fmt.Errorf("sdk: encode arguments of reducer %q: %w", name, err)
	}
	return c.CallReducerRaw(ctx, name, encoded)
}

// CallReducerRaw is CallReducer for arguments that are already BSATN-encoded.
func (c *Connection) CallReducerRaw(ctx context.Context, name string, args []byte) error {
	msg, err := c.request(ctx, func(id uint32) []byte { return encodeCallReducer(id, name, args) })
	if err != nil {
		return fmt.Errorf("sdk: call reducer %q: %w", name, err)
	}
	switch msg.reducer.kind {
	case reducerOutcomeOk, reducerOutcomeOkEmpty:
		return nil
	case reducerOutcomeErr:
		return &ReducerError{Reducer: name, Message: decodeReducerMessage(msg.reducer.errBytes)}
	default:
		return &ReducerError{Reducer: name, Message: msg.errText, Internal: true}
	}
}

// ProcedureError is returned when the host fails to run a procedure, for example because it trapped.
type ProcedureError struct {
	Procedure string
	Message   string
}

// Error implements error.
func (e *ProcedureError) Error() string {
	return fmt.Sprintf("sdk: procedure %q failed: %s", e.Procedure, e.Message)
}

// CallProcedure invokes a procedure and decodes its return value. Args and Ret are
// structs or other encodable types, matching the bindings.Procedure declaration.
//
//	n, err := sdk.CallProcedure[struct{}, uint64](ctx, conn, "count_players", struct{}{})
//
// Procedures don't change the client cache by themselves; subscribed tables update as
// usual when the procedure commits a transaction.
func CallProcedure[Args, Ret any](ctx context.Context, c *Connection, name string, args Args) (Ret, error) {
	var zero Ret
	encoded, err := bsatn.Marshal(args)
	if err != nil {
		return zero, fmt.Errorf("sdk: encode arguments of procedure %q: %w", name, err)
	}
	msg, err := c.request(ctx, func(id uint32) []byte { return encodeCallProcedure(id, name, encoded) })
	if err != nil {
		return zero, fmt.Errorf("sdk: call procedure %q: %w", name, err)
	}
	if msg.procedureFailed {
		return zero, &ProcedureError{Procedure: name, Message: msg.errText}
	}
	ret, err := bsatn.Unmarshal[Ret](msg.procedureReturned)
	if err != nil {
		return zero, fmt.Errorf("sdk: decode result of procedure %q: %w", name, err)
	}
	return ret, nil
}

// decodeReducerMessage reads the reducer error value. Reducers return string errors,
// so anything else is shown as raw bytes instead of being dropped.
func decodeReducerMessage(raw []byte) string {
	r := bsatn.NewReader(raw)
	msg := r.String()
	r.ExpectEOF()
	if r.Err() != nil {
		return fmt.Sprintf("%x", raw)
	}
	return msg
}

// Query runs a one-off SQL query and decodes the rows of the named table.
//
//	players, err := sdk.Query[Player](ctx, conn, "player", "SELECT * FROM player WHERE name = 'alice'")
func Query[T any](ctx context.Context, c *Connection, table, sql string) ([]T, error) {
	rows, err := c.QueryRaw(ctx, sql)
	if err != nil {
		return nil, err
	}
	return DecodeRows[T](rows[table])
}

// QueryRaw runs a one-off SQL query and returns the matching rows as raw BSATN per table.
func (c *Connection) QueryRaw(ctx context.Context, sql string) (map[string][][]byte, error) {
	msg, err := c.request(ctx, func(id uint32) []byte { return encodeOneOffQuery(id, sql) })
	if err != nil {
		return nil, fmt.Errorf("sdk: query %q: %w", sql, err)
	}
	if msg.errText != "" {
		return nil, fmt.Errorf("sdk: query %q: %s", sql, msg.errText)
	}
	return msg.rows, nil
}

// Subscription is a set of SQL queries whose rows the server keeps in the local cache.
type Subscription struct {
	conn       *Connection
	querySetID uint32

	failed chan struct{}
	err    error
}

func (s *Subscription) fail(err error) {
	s.err = err
	close(s.failed)
}

// Failed is closed if the server later drops the subscription with an error.
func (s *Subscription) Failed() <-chan struct{} { return s.failed }

// Err returns the error that dropped the subscription. It is only valid after Failed is closed.
func (s *Subscription) Err() error { return s.err }

// Subscribe starts a subscription and waits until the server has sent the initial rows.
// Queries are SQL such as "SELECT * FROM player".
func (c *Connection) Subscribe(ctx context.Context, queries ...string) (*Subscription, error) {
	if len(queries) == 0 {
		return nil, errors.New("sdk: Subscribe needs at least one query")
	}
	c.mu.Lock()
	c.nextQuerySet++
	sub := &Subscription{conn: c, querySetID: c.nextQuerySet, failed: make(chan struct{})}
	c.subs[sub.querySetID] = sub
	c.mu.Unlock()

	msg, err := c.request(ctx, func(id uint32) []byte { return encodeSubscribe(id, sub.querySetID, queries) })
	if err == nil && msg.tag == serverSubscriptionError {
		err = &SubscriptionError{Message: msg.errText}
	}
	if err != nil {
		c.mu.Lock()
		delete(c.subs, sub.querySetID)
		c.mu.Unlock()
		return nil, fmt.Errorf("sdk: subscribe: %w", err)
	}
	return sub, nil
}

// Unsubscribe stops the subscription and removes rows no other subscription covers.
func (s *Subscription) Unsubscribe(ctx context.Context) error {
	_, err := s.conn.request(ctx, func(id uint32) []byte { return encodeUnsubscribe(id, s.querySetID) })
	if err != nil {
		return fmt.Errorf("sdk: unsubscribe: %w", err)
	}
	s.conn.mu.Lock()
	delete(s.conn.subs, s.querySetID)
	s.conn.mu.Unlock()
	return nil
}
