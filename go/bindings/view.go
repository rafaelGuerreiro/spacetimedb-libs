package bindings

import (
	"fmt"
	"reflect"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// ViewContext carries the caller of a view. Views are read-only: read tables through
// their handles, as in reducers.
type ViewContext struct {
	// Sender is the identity of the client the view is computed for.
	Sender bsatn.Identity
}

// AnonymousViewContext is the context of a view that doesn't depend on the caller, so
// the server can share one result between all clients.
type AnonymousViewContext struct{}

type viewSchema struct {
	name       string
	params     []algField
	returnType algType
	// call decodes args, runs the view and returns the BSATN of its result.
	call func(sender bsatn.Identity, args *bsatn.Reader) ([]byte, error)
}

func (v *viewSchema) encode(w *bsatn.Writer, index uint32, anonymous bool) {
	w.String(v.name)
	w.U32(index)
	w.Bool(true) // is_public: the host supports only public views
	w.Bool(anonymous)
	encodeFields(w, v.params)
	v.returnType.encode(w)
}

// View registers a public view that returns a list of rows computed for the caller.
// Clients subscribe to it like a table: SELECT * FROM <name>. Args is a struct of the
// view's parameters, as for Reducer. Row is a struct: either a table's row type or any
// named struct.
//
//	bindings.View("my_players", func(ctx *bindings.ViewContext, _ struct{}) ([]Player, error) {
//		return playersByOwner.Filter(ctx.Sender)
//	})
//
// If fn returns an error the view traps, because the host has no channel to report
// view errors. Like NewTable, it panics on an invalid declaration.
func View[Args, Row any](name string, fn func(ctx *ViewContext, args Args) ([]Row, error)) {
	registerView(name, &registry.views, listReturn[Row], encodeRows[Row], func(sender bsatn.Identity, a Args) ([]Row, error) {
		return fn(&ViewContext{Sender: sender}, a)
	})
}

// OptionalView is like View but returns at most one row: a nil result means no row.
func OptionalView[Args, Row any](name string, fn func(ctx *ViewContext, args Args) (*Row, error)) {
	registerView(name, &registry.views, optionReturn[Row], encodeOptionalRow[Row], func(sender bsatn.Identity, a Args) (*Row, error) {
		return fn(&ViewContext{Sender: sender}, a)
	})
}

// AnonymousView registers a view that doesn't depend on the caller.
func AnonymousView[Args, Row any](name string, fn func(ctx *AnonymousViewContext, args Args) ([]Row, error)) {
	registerView(name, &registry.anonViews, listReturn[Row], encodeRows[Row], func(_ bsatn.Identity, a Args) ([]Row, error) {
		return fn(&AnonymousViewContext{}, a)
	})
}

func listReturn[Row any](ref uint32) algType   { return array(algType{kind: kindRef, ref: ref}) }
func optionReturn[Row any](ref uint32) algType { return option(algType{kind: kindRef, ref: ref}) }

func registerView[Args, Result any](name string, list *[]*viewSchema, shape func(ref uint32) algType, encode func(*bsatn.Writer, Result) error, fn func(sender bsatn.Identity, args Args) (Result, error)) {
	rowType := resultRowType(reflect.TypeFor[Result]())
	params, err := paramsOf(reflect.TypeFor[Args]())
	if err != nil {
		panic(fmt.Sprintf("spacetimedb: view %q: %s", name, err))
	}
	if rowType.Kind() != reflect.Struct {
		panic(fmt.Sprintf("spacetimedb: view %q must return rows that are structs, got %s", name, rowType))
	}
	ref, err := namedRef(rowType)
	if err != nil {
		panic(fmt.Sprintf("spacetimedb: view %q row type: %s", name, err))
	}
	*list = append(*list, &viewSchema{
		name:       name,
		params:     params,
		returnType: shape(ref),
		call: func(sender bsatn.Identity, r *bsatn.Reader) ([]byte, error) {
			args, err := bsatn.Decode[Args](r)
			if err == nil {
				r.ExpectEOF()
				err = r.Err()
			}
			if err != nil {
				return nil, fmt.Errorf("view %q: decode arguments: %w", name, err)
			}
			result, err := fn(sender, args)
			if err != nil {
				return nil, fmt.Errorf("view %q: %w", name, err)
			}
			w := bsatn.NewWriter(64)
			w.Tag(viewResultRowData)
			if err := encode(w, result); err != nil {
				return nil, fmt.Errorf("view %q: encode result: %w", name, err)
			}
			return w.Bytes(), nil
		},
	})
}

// viewResultRowData is the ViewResultHeader tag that says rows follow as a BSATN array.
const viewResultRowData = 0

func encodeRows[Row any](w *bsatn.Writer, rows []Row) error { return bsatn.Encode(w, rows) }

// encodeOptionalRow writes an optional row as an array of zero or one row, as the host expects.
func encodeOptionalRow[Row any](w *bsatn.Writer, row *Row) error {
	if row == nil {
		w.ArrayLen(0)
		return nil
	}
	w.ArrayLen(1)
	return bsatn.Encode(w, *row)
}

// resultRowType unwraps []Row or *Row to Row.
func resultRowType(t reflect.Type) reflect.Type {
	if t.Kind() == reflect.Slice || t.Kind() == reflect.Pointer {
		return t.Elem()
	}
	return t
}

// dispatchView runs a view and returns its BSATN result. Errors become traps in the caller.
func dispatchView(list []*viewSchema, id int, sender bsatn.Identity, args []byte) ([]byte, error) {
	if id < 0 || id >= len(list) {
		return nil, fmt.Errorf("spacetimedb: unknown view id %d (module has %d)", id, len(list))
	}
	return list[id].call(sender, bsatn.NewReader(args))
}
