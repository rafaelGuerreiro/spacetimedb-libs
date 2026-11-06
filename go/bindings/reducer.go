package bindings

import (
	"errors"
	"fmt"
	"reflect"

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

// Identity returns the identity of this database. Scheduled reducers are called with it as Sender.
func (c *ReducerContext) Identity() bsatn.Identity { return bsatn.Identity(sys.moduleIdentity()) }

type reducerSchema struct {
	name    string
	params  []algField
	private bool // lifecycle reducers are not callable by clients
	call    func(ctx *ReducerContext, args *bsatn.Reader) error
}

func (r *reducerSchema) encode(w *bsatn.Writer) {
	w.String(r.name)
	encodeFields(w, r.params)
	if r.private {
		w.Tag(visibilityPrivate)
	} else {
		w.Tag(visibilityClientCallable)
	}
	product().encode(w)          // ok_return_type: unit
	scalar(kindString).encode(w) // err_return_type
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

// Reducer registers a client-callable reducer. Args is a struct whose exported fields
// are the reducer's parameters, in order. Parameter names are the snake_case field
// names, or the `stdb:"name=..."` tag.
//
// Arguments are decoded and validated before fn runs, so fn never sees a half-decoded
// value. Returning an error rolls back the transaction and sends the message to the caller.
//
//	type AddPlayer struct{ Name string }
//
//	bindings.Reducer("add_player", func(ctx *bindings.ReducerContext, a AddPlayer) error { ... })
//
// Like NewTable, it panics on an invalid declaration.
func Reducer[Args any](name string, fn func(ctx *ReducerContext, args Args) error) {
	params, err := paramsOf(reflect.TypeFor[Args]())
	if err != nil {
		panic(fmt.Sprintf("spacetimedb: reducer %q: %s", name, err))
	}
	register(name, params, false, typedCall(name, fn))
}

// ReducerNoArgs registers a client-callable reducer that takes no arguments.
func ReducerNoArgs(name string, fn func(ctx *ReducerContext) error) {
	Reducer(name, func(ctx *ReducerContext, _ struct{}) error { return fn(ctx) })
}

// ScheduledReducer registers the reducer that runs for rows of a table declared with
// ScheduledBy(name). It receives the due row. Like every reducer it is callable by
// clients, so it rejects any caller other than the module's own scheduler.
func ScheduledReducer[T any](name string, table *Table[T], fn func(ctx *ReducerContext, row T) error) {
	params := []algField{{name: "arg", typ: algType{kind: kindRef, ref: table.schema.typeRef}}}
	register(name, params, false, typedCall(name, func(ctx *ReducerContext, row T) error {
		if ctx.Sender != ctx.Identity() {
			return fmt.Errorf("reducer %q can only be called by the module's scheduler", name)
		}
		return fn(ctx, row)
	}))
}

// typedCall decodes the arguments, rejects malformed ones, then runs fn.
func typedCall[A any](name string, fn func(ctx *ReducerContext, args A) error) func(*ReducerContext, *bsatn.Reader) error {
	return func(ctx *ReducerContext, r *bsatn.Reader) error {
		args, err := bsatn.Decode[A](r)
		if err == nil {
			r.ExpectEOF()
			err = r.Err()
		}
		if err != nil {
			return fmt.Errorf("reducer %q: decode arguments: %w", name, err)
		}
		return fn(ctx, args)
	}
}

// paramsOf derives reducer parameters from the fields of an argument struct.
func paramsOf(t reflect.Type) ([]algField, error) {
	if t.Kind() != reflect.Struct {
		return nil, fmt.Errorf("argument type %s must be a struct", t)
	}
	product, err := structType(t)
	if err != nil {
		return nil, err
	}
	return product.fields, nil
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
	register(name, nil, true, typedCall(name, func(ctx *ReducerContext, _ struct{}) error { return fn(ctx) }))
	registry.lifecycles = append(registry.lifecycles, lifecycleBinding{kind: kind, reducer: len(registry.reducers) - 1})
}

func register(name string, params []algField, private bool, call func(*ReducerContext, *bsatn.Reader) error) {
	if name == "" {
		panic("spacetimedb: reducer name must not be empty")
	}
	registry.reducers = append(registry.reducers, &reducerSchema{name: name, params: params, private: private, call: call})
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
