package bindings

import (
	"errors"
	"fmt"
	"reflect"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// ProcedureContext carries the caller of a procedure. Unlike a reducer, a procedure
// isn't wrapped in a transaction: open one with WithTx before touching tables.
type ProcedureContext struct {
	Sender       bsatn.Identity
	ConnectionID *bsatn.ConnectionID
	Timestamp    bsatn.Timestamp
}

// Identity returns the identity of this database.
func (c *ProcedureContext) Identity() bsatn.Identity { return bsatn.Identity(sys.moduleIdentity()) }

// WithTx runs fn inside a mutable transaction. It commits when fn returns nil and
// aborts when it returns an error, which WithTx then returns. Table and index
// operations only work inside fn.
func (c *ProcedureContext) WithTx(fn func() error) error {
	if _, err := sys.startTx(); err != nil {
		return fmt.Errorf("spacetimedb: start transaction: %w", err)
	}
	if err := fn(); err != nil {
		if abortErr := sys.abortTx(); abortErr != nil {
			return errors.Join(err, fmt.Errorf("spacetimedb: abort transaction: %w", abortErr))
		}
		return err
	}
	if err := sys.commitTx(); err != nil {
		return fmt.Errorf("spacetimedb: commit transaction: %w", err)
	}
	return nil
}

type procedureSchema struct {
	name       string
	params     []algField
	returnType algType
	// call decodes args, runs the procedure and returns the BSATN of its result.
	call func(ctx *ProcedureContext, args *bsatn.Reader) ([]byte, error)
}

func (p *procedureSchema) encode(w *bsatn.Writer) {
	w.String(p.name)
	encodeFields(w, p.params)
	p.returnType.encode(w)
	w.Tag(visibilityClientCallable)
}

// Procedure registers a client-callable procedure: a function that returns a value
// and can open transactions. Args is a struct of parameters, as for Reducer, and Ret is
// any encodable type (struct{} for none).
//
//	bindings.Procedure("count_players", func(ctx *bindings.ProcedureContext, _ struct{}) (uint64, error) {
//		var n uint64
//		err := ctx.WithTx(func() (err error) { n, err = players.Count(); return })
//		return n, err
//	})
//
// If fn returns an error the procedure traps, because the host expects a result of type
// Ret. Return an error value inside Ret to report failures to the caller.
func Procedure[Args, Ret any](name string, fn func(ctx *ProcedureContext, args Args) (Ret, error)) {
	if name == "" {
		panic("spacetimedb: procedure name must not be empty")
	}
	params, err := paramsOf(reflect.TypeFor[Args]())
	if err != nil {
		panic(fmt.Sprintf("spacetimedb: procedure %q: %s", name, err))
	}
	ret, err := typeOf(reflect.TypeFor[Ret]())
	if err != nil {
		panic(fmt.Sprintf("spacetimedb: procedure %q return type: %s", name, err))
	}
	registry.procedures = append(registry.procedures, &procedureSchema{
		name:       name,
		params:     params,
		returnType: ret,
		call: func(ctx *ProcedureContext, r *bsatn.Reader) ([]byte, error) {
			args, err := bsatn.Decode[Args](r)
			if err == nil {
				r.ExpectEOF()
				err = r.Err()
			}
			if err != nil {
				return nil, fmt.Errorf("procedure %q: decode arguments: %w", name, err)
			}
			result, err := fn(ctx, args)
			if err != nil {
				return nil, fmt.Errorf("procedure %q: %w", name, err)
			}
			return bsatn.Marshal(result)
		},
	})
}

func dispatchProcedure(id int, ctx *ProcedureContext, args []byte) ([]byte, error) {
	if id < 0 || id >= len(registry.procedures) {
		return nil, fmt.Errorf("spacetimedb: unknown procedure id %d (module has %d)", id, len(registry.procedures))
	}
	return registry.procedures[id].call(ctx, bsatn.NewReader(args))
}
