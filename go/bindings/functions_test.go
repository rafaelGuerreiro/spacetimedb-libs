package bindings

import (
	"bytes"
	"errors"
	"strings"
	"testing"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

type noArgs = struct{}

func TestViewIsRegisteredWithRowRefAndShape(t *testing.T) {
	tbl, _ := setup(t)
	View("all_items", func(*ViewContext, noArgs) ([]item, error) { return tbl.All() })
	OptionalView("first_item", func(*ViewContext, noArgs) (*item, error) { return nil, nil })
	AnonymousView("anon_items", func(*AnonymousViewContext, noArgs) ([]item, error) { return tbl.All() })

	if len(registry.views) != 2 || len(registry.anonViews) != 1 {
		t.Fatalf("views = %d, anonymous = %d", len(registry.views), len(registry.anonViews))
	}
	rowRef := tbl.schema.typeRef
	list := registry.views[0].returnType
	if list.kind != kindArray || list.elem.kind != kindRef || list.elem.ref != rowRef {
		t.Fatalf("list view must return an array of the table's row ref, got %+v", list)
	}
	opt := registry.views[1].returnType
	if opt.kind != kindSum || opt.fields[0].typ.kind != kindRef || opt.fields[0].typ.ref != rowRef {
		t.Fatalf("optional view must return an option of the row ref, got %+v", opt)
	}
	if len(registry.typespace) != 1 {
		t.Fatalf("views over a table's row type must not add typespace entries, got %d", len(registry.typespace))
	}
}

func TestViewResultStartsWithRowDataHeader(t *testing.T) {
	tbl, host := setup(t)
	fillItems(t, tbl, "a")
	_ = host
	View("all_items", func(*ViewContext, noArgs) ([]item, error) { return tbl.All() })

	got, err := dispatchView(registry.views, 0, bsatn.Identity{}, nil)
	if err != nil {
		t.Fatal(err)
	}
	want := append([]byte{viewResultRowData, 1, 0, 0, 0}, itemBytes(1, "a")...)
	if !bytes.Equal(got, want) {
		t.Fatalf("got % x, want % x", got, want)
	}
}

func itemBytes(id uint64, name string) []byte {
	b, err := bsatn.Marshal(item{ID: id, Name: name})
	if err != nil {
		panic(err)
	}
	return b
}

func TestOptionalViewWritesZeroOrOneRowArray(t *testing.T) {
	setup(t)
	var row *item
	OptionalView("maybe", func(*ViewContext, noArgs) (*item, error) { return row, nil })

	none, err := dispatchView(registry.views, 0, bsatn.Identity{}, nil)
	if err != nil || !bytes.Equal(none, []byte{viewResultRowData, 0, 0, 0, 0}) {
		t.Fatalf("nil result = % x, %v", none, err)
	}
	row = &item{ID: 3, Name: "x"}
	some, err := dispatchView(registry.views, 0, bsatn.Identity{}, nil)
	if err != nil || !bytes.Equal(some, append([]byte{viewResultRowData, 1, 0, 0, 0}, itemBytes(3, "x")...)) {
		t.Fatalf("one row = % x, %v", some, err)
	}
}

func TestViewReceivesSenderAndDecodedArguments(t *testing.T) {
	setup(t)
	type minID struct{ Min uint64 }
	var gotSender bsatn.Identity
	var gotMin uint64
	View("since", func(ctx *ViewContext, a minID) ([]item, error) {
		gotSender, gotMin = ctx.Sender, a.Min
		return nil, nil
	})
	args, _ := bsatn.Marshal(minID{Min: 7})
	if _, err := dispatchView(registry.views, 0, bsatn.Identity{9}, args); err != nil {
		t.Fatal(err)
	}
	if gotSender != (bsatn.Identity{9}) || gotMin != 7 {
		t.Fatalf("sender = %v, min = %d", gotSender, gotMin)
	}
	if _, err := dispatchView(registry.views, 0, bsatn.Identity{}, []byte{1}); err == nil {
		t.Fatal("malformed arguments must fail")
	}
}

func TestViewWithNewRowTypeAddsNamedEntry(t *testing.T) {
	setup(t)
	type summary struct{ Total uint64 }
	View("summaries", func(*ViewContext, noArgs) ([]summary, error) { return nil, nil })
	last := registry.typespace[len(registry.typespace)-1]
	if last.name != "summary" || last.typ.kind != kindProduct {
		t.Fatalf("typespace tail = %+v", last)
	}
}

func TestViewPanicsOnBadDeclarations(t *testing.T) {
	setup(t)
	for name, fn := range map[string]func(){
		"non-struct rows": func() { View("v", func(*ViewContext, noArgs) ([]string, error) { return nil, nil }) },
		"anonymous rows": func() {
			View("v", func(*ViewContext, noArgs) ([]struct{ A uint8 }, error) { return nil, nil })
		},
		"non-struct args": func() { View("v", func(*ViewContext, string) ([]item, error) { return nil, nil }) },
	} {
		t.Run(name, func(t *testing.T) {
			defer func() {
				if recover() == nil {
					t.Fatal("expected a panic")
				}
			}()
			fn()
		})
	}
}

func TestCallViewReturnsHostStatusAndWritesSink(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	AnonymousView("anon", func(*AnonymousViewContext, noArgs) ([]item, error) { return nil, nil })

	if status := callView(registry.anonViews, 0, bsatn.Identity{}, 0, 4); status != hostReturnedView {
		t.Fatalf("status = %d, want %d", status, hostReturnedView)
	}
	if got := host.sinks[4]; !bytes.Equal(got, []byte{viewResultRowData, 0, 0, 0, 0}) {
		t.Fatalf("sink = % x", got)
	}
}

func TestFailingViewTrapsAfterLogging(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	View("bad", func(*ViewContext, noArgs) ([]item, error) { return nil, errors.New("db down") })

	defer func() {
		if recover() == nil {
			t.Fatal("a failing view must trap")
		}
		if len(host.logs) != 1 || !strings.Contains(host.logs[0], "db down") {
			t.Fatalf("the error must be logged before trapping, logs = %v", host.logs)
		}
	}()
	callView(registry.views, 0, bsatn.Identity{}, 0, 1)
}

func TestProcedureReturnsEncodedValue(t *testing.T) {
	setup(t)
	type request struct{ Times uint8 }
	Procedure("double", func(_ *ProcedureContext, r request) (uint32, error) { return uint32(r.Times) * 2, nil })

	if p := registry.procedures[0]; len(p.params) != 1 || p.params[0].name != "times" || p.returnType.kind != kindU32 {
		t.Fatalf("procedure schema = %+v", p)
	}
	got, err := dispatchProcedure(0, &ProcedureContext{}, []byte{21})
	if err != nil || !bytes.Equal(got, []byte{42, 0, 0, 0}) {
		t.Fatalf("result = % x, %v", got, err)
	}
}

func TestCallProcedureWritesSinkAndTrapsOnError(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	Procedure("ok", func(*ProcedureContext, noArgs) (bool, error) { return true, nil })
	Procedure("fail", func(*ProcedureContext, noArgs) (bool, error) { return false, errors.New("nope") })

	if status := callProcedure(0, [4]uint64{}, 0, 0, 0, 0, 5); status != 0 || !bytes.Equal(host.sinks[5], []byte{1}) {
		t.Fatalf("status = %d, sink = % x", status, host.sinks[5])
	}
	defer func() {
		if recover() == nil {
			t.Fatal("a failing procedure must trap")
		}
	}()
	callProcedure(1, [4]uint64{}, 0, 0, 0, 0, 6)
}

func TestWithTxCommitsOnSuccessAndAbortsOnError(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	ctx := &ProcedureContext{}

	if err := ctx.WithTx(func() error { return nil }); err != nil {
		t.Fatal(err)
	}
	boom := errors.New("boom")
	if err := ctx.WithTx(func() error { return boom }); !errors.Is(err, boom) {
		t.Fatalf("err = %v, want the callback's error", err)
	}
	if got := strings.Join(host.txLog, ","); got != "start,commit,start,abort" {
		t.Fatalf("transaction log = %s", got)
	}
}

func TestWithTxReportsStartFailureWithoutRunningCallback(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	host.inTx = true // a transaction is already open
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	ran := false
	err := (&ProcedureContext{}).WithTx(func() error { ran = true; return nil })
	if err == nil || ran {
		t.Fatalf("err = %v, ran = %v; want a start error and no callback", err, ran)
	}
}

func TestCallablesShareOneNamespace(t *testing.T) {
	tbl, _ := setup(t)
	ReducerNoArgs("same", func(*ReducerContext) error { return nil })
	View("same", func(*ViewContext, noArgs) ([]item, error) { return tbl.All() })
	if _, err := encodeModuleDef(); err == nil || !strings.Contains(err.Error(), "collides") {
		t.Fatalf("err = %v, want a name collision", err)
	}
}

func TestModuleDefIncludesViewAndProcedureSections(t *testing.T) {
	tbl, _ := setup(t)
	View("v", func(*ViewContext, noArgs) ([]item, error) { return tbl.All() })
	Procedure("p", func(*ProcedureContext, noArgs) (bool, error) { return true, nil })
	def, err := encodeModuleDef()
	if err != nil {
		t.Fatal(err)
	}
	// Sections: typespace, types, tables, procedures, views, case policy.
	if def[0] != rawModuleDefV10Tag || def[1] != 6 {
		t.Fatalf("header = % x, want 6 sections", def[:5])
	}
}
