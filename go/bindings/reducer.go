package bindings

import (
	"errors"
	"fmt"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// ReducerContext carries the caller and time of a reducer invocation.
// Get randomness and time from here, never from the standard library:
// modules can't use OS clocks or entropy.
type ReducerContext struct {
	// Sender is the identity of the caller.
	Sender bsatn.Identity
	// ConnectionID is nil when the reducer wasn't called by a client connection,
	// for example when a scheduled reducer runs.
	ConnectionID *bsatn.ConnectionID
	// Timestamp is the host time at which the reducer started.
	Timestamp bsatn.Timestamp
}

type reducerSchema struct {
	name       string
	params     []Field
	visibility uint8
	call       func(ctx *ReducerContext, args *bsatn.Reader) error
}

func (r *reducerSchema) encode(w *bsatn.Writer) {
	w.String(r.name)
	encodeFields(w, r.params)
	w.Tag(r.visibility)
	Unit.encode(w)   // ok_return_type
	String.encode(w) // err_return_type
}

type lifecycleKind uint8

const (
	lifecycleInit lifecycleKind = iota
	lifecycleOnConnect
	lifecycleOnDisconnect
)

type lifecycleBinding struct {
	kind    lifecycleKind
	reducer int
}

// Reducer registers a client-callable reducer.
//
// params describes the wire arguments and decode reads them. The dispatcher checks
// the reader for errors and trailing bytes before calling fn, so fn never sees a
// half-decoded argument. Returning an error rolls back the transaction and sends
// the error message to the caller.
func Reducer[A any](name string, params []Field, decode func(r *bsatn.Reader) A, fn func(ctx *ReducerContext, args A) error) {
	register(name, params, visibilityClientCallable, typedCall(name, decode, fn))
}

// typedCall decodes arguments, rejects malformed ones, then runs fn.
func typedCall[A any](name string, decode func(r *bsatn.Reader) A, fn func(ctx *ReducerContext, args A) error) func(*ReducerContext, *bsatn.Reader) error {
	return func(ctx *ReducerContext, r *bsatn.Reader) error {
		args := decode(r)
		r.ExpectEOF()
		if err := r.Err(); err != nil {
			return fmt.Errorf("reducer %q: decode arguments: %w", name, err)
		}
		return fn(ctx, args)
	}
}

// ReducerNoArgs registers a client-callable reducer that takes no arguments.
func ReducerNoArgs(name string, fn func(ctx *ReducerContext) error) {
	Reducer(name, nil, func(*bsatn.Reader) struct{} { return struct{}{} }, func(ctx *ReducerContext, _ struct{}) error {
		return fn(ctx)
	})
}

// PrivateReducer registers a reducer that only the module itself can invoke,
// typically as the target of a scheduled table.
func PrivateReducer[A any](name string, params []Field, decode func(r *bsatn.Reader) A, fn func(ctx *ReducerContext, args A) error) {
	register(name, params, visibilityPrivate, typedCall(name, decode, fn))
}

// OnInit registers the reducer that runs once when the database is first published.
func OnInit(fn func(ctx *ReducerContext) error) { lifecycle("init", lifecycleInit, fn) }

// OnClientConnected registers the reducer that runs when a client connects.
// Returning an error rejects the connection.
func OnClientConnected(fn func(ctx *ReducerContext) error) {
	lifecycle("client_connected", lifecycleOnConnect, fn)
}

// OnClientDisconnected registers the reducer that runs when a client disconnects.
func OnClientDisconnected(fn func(ctx *ReducerContext) error) {
	lifecycle("client_disconnected", lifecycleOnDisconnect, fn)
}

func lifecycle(name string, kind lifecycleKind, fn func(ctx *ReducerContext) error) {
	for _, l := range registry.lifecycles {
		if l.kind == kind {
			panic(fmt.Sprintf("spacetimedb: lifecycle reducer %q is registered twice", name))
		}
	}
	register(name, nil, visibilityPrivate, func(ctx *ReducerContext, r *bsatn.Reader) error {
		r.ExpectEOF()
		if err := r.Err(); err != nil {
			return fmt.Errorf("reducer %q: unexpected arguments: %w", name, err)
		}
		return fn(ctx)
	})
	registry.lifecycles = append(registry.lifecycles, lifecycleBinding{kind: kind, reducer: len(registry.reducers) - 1})
}

func register(name string, params []Field, visibility uint8, call func(*ReducerContext, *bsatn.Reader) error) {
	if name == "" {
		panic("spacetimedb: reducer name must not be empty")
	}
	registry.reducers = append(registry.reducers, &reducerSchema{name: name, params: params, visibility: visibility, call: call})
}

// errUnknownReducer is returned when the host asks for a reducer id that was never registered.
var errUnknownReducer = errors.New("spacetimedb: unknown reducer id")

// dispatchReducer runs reducer id. A non-nil error becomes the reducer's failure message.
func dispatchReducer(id int, ctx *ReducerContext, args []byte) error {
	if id < 0 || id >= len(registry.reducers) {
		return fmt.Errorf("%w %d (module has %d reducers)", errUnknownReducer, id, len(registry.reducers))
	}
	return registry.reducers[id].call(ctx, bsatn.NewReader(args))
}
