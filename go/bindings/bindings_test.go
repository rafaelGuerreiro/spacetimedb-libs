package bindings

import (
	"encoding/hex"
	"errors"
	"strings"
	"testing"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

type item struct {
	ID   uint64
	Name string
}

func itemDef() TableDef[item] {
	return TableDef[item]{
		Name:       "item",
		Access:     Public,
		PrimaryKey: "id",
		AutoInc:    "id",
		Indexes:    []IndexDef{{Columns: []string{"name"}, Unique: true}},
		Columns:    []Field{Col("id", U64), Col("name", String)},
		Encode: func(w *bsatn.Writer, it item) {
			w.U64(it.ID)
			w.String(it.Name)
		},
		Decode:     func(r *bsatn.Reader) item { return item{ID: r.U64(), Name: r.String()} },
		SetAutoInc: func(it *item, r *bsatn.Reader) { it.ID = r.U64() },
	}
}

// setup resets global state, registers the item table and installs a fake host.
func setup(t *testing.T) (*Table[item], *fakeHost) {
	t.Helper()
	resetRegistry()
	host := newFakeHost()
	restore := installFakeHost(host)
	t.Cleanup(func() {
		restore()
		resetRegistry()
	})
	return NewTable(itemDef()), host
}

func byID(tbl *Table[item]) *Index[item, uint64] {
	return NewIndex(tbl, []string{"id"}, func(w *bsatn.Writer, id uint64) { w.U64(id) })
}

func byName(tbl *Table[item]) *Index[item, string] {
	return NewIndex(tbl, []string{"name"}, func(w *bsatn.Writer, n string) { w.String(n) })
}

func TestInsertPopulatesAutoIncrementColumn(t *testing.T) {
	tbl, _ := setup(t)
	a, err := tbl.Insert(item{Name: "a"})
	if err != nil {
		t.Fatal(err)
	}
	b, err := tbl.Insert(item{Name: "b"})
	if err != nil {
		t.Fatal(err)
	}
	if a.ID != 1 || b.ID != 2 {
		t.Fatalf("ids = %d, %d; want 1, 2", a.ID, b.ID)
	}
}

func TestInsertKeepsExplicitIDWhenHostGeneratesNothing(t *testing.T) {
	tbl, _ := setup(t)
	got, err := tbl.Insert(item{ID: 42, Name: "x"})
	if err != nil {
		t.Fatal(err)
	}
	if got.ID != 42 {
		t.Fatalf("ID = %d, want 42", got.ID)
	}
}

func TestInsertReportsUniqueViolation(t *testing.T) {
	tbl, _ := setup(t)
	if _, err := tbl.Insert(item{Name: "dup"}); err != nil {
		t.Fatal(err)
	}
	_, err := tbl.Insert(item{Name: "dup"})
	if !errors.Is(err, ErrUniqueAlreadyExists) {
		t.Fatalf("err = %v, want ErrUniqueAlreadyExists", err)
	}
	if !strings.Contains(err.Error(), `"item"`) {
		t.Fatalf("error %q should name the table", err)
	}
}

func TestAllAndCount(t *testing.T) {
	tbl, _ := setup(t)
	for _, n := range []string{"a", "b", "c"} {
		if _, err := tbl.Insert(item{Name: n}); err != nil {
			t.Fatal(err)
		}
	}
	rows, err := tbl.All()
	if err != nil || len(rows) != 3 || rows[2].Name != "c" {
		t.Fatalf("All() = %v, %v", rows, err)
	}
	if n, err := tbl.Count(); err != nil || n != 3 {
		t.Fatalf("Count() = %d, %v", n, err)
	}
}

func TestIndexFindFilterDelete(t *testing.T) {
	tbl, _ := setup(t)
	for _, n := range []string{"a", "b"} {
		if _, err := tbl.Insert(item{Name: n}); err != nil {
			t.Fatal(err)
		}
	}
	got, found, err := byName(tbl).Find("b")
	if err != nil || !found || got.ID != 2 {
		t.Fatalf("Find(b) = %v, %v, %v", got, found, err)
	}
	if _, found, _ := byID(tbl).Find(99); found {
		t.Fatal("Find(99) found a row")
	}
	n, err := byName(tbl).Delete("a")
	if err != nil || n != 1 {
		t.Fatalf("Delete(a) = %d, %v", n, err)
	}
	if count, _ := tbl.Count(); count != 1 {
		t.Fatalf("Count() = %d after delete, want 1", count)
	}
}

func TestIndexUpdateReplacesRow(t *testing.T) {
	tbl, _ := setup(t)
	if _, err := tbl.Insert(item{Name: "old"}); err != nil {
		t.Fatal(err)
	}
	if _, err := byID(tbl).Update(item{ID: 1, Name: "new"}); err != nil {
		t.Fatal(err)
	}
	got, _, _ := byID(tbl).Find(1)
	if got.Name != "new" {
		t.Fatalf("Name = %q, want new", got.Name)
	}
}

func TestIndexUpdateMissingRowReturnsNoSuchRow(t *testing.T) {
	tbl, _ := setup(t)
	_, err := byID(tbl).Update(item{ID: 7, Name: "ghost"})
	if !errors.Is(err, ErrNoSuchRow) {
		t.Fatalf("err = %v, want ErrNoSuchRow", err)
	}
}

func TestNonUniqueIndexRejectsUpdate(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	def := itemDef()
	def.Indexes = []IndexDef{{Columns: []string{"name"}}}
	tbl := NewTable(def)
	_, err := byName(tbl).Update(item{ID: 1, Name: "x"})
	if err == nil || !strings.Contains(err.Error(), "not unique") {
		t.Fatalf("err = %v, want a not-unique error", err)
	}
}

func TestFindFailsWhenIndexMatchesManyRows(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	tbl := NewTable(itemDef())
	// Bypass uniqueness the way a non-unique index would allow.
	host.rows[1] = [][]byte{{1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0}, {2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0}}
	_, _, err := byName(tbl).Find("")
	if err == nil || !strings.Contains(err.Error(), "matched 2 rows") {
		t.Fatalf("err = %v, want a multiple-match error", err)
	}
}

func TestNewIndexPanicsForUndeclaredIndex(t *testing.T) {
	tbl, _ := setup(t)
	defer func() {
		if recover() == nil {
			t.Fatal("expected a panic for an undeclared index")
		}
	}()
	NewIndex(tbl, []string{"nope"}, func(*bsatn.Writer, uint64) {})
}

func TestNewTableRejectsInvalidDeclarations(t *testing.T) {
	tests := map[string]func(*TableDef[item]){
		"empty name":              func(d *TableDef[item]) { d.Name = "" },
		"no columns":              func(d *TableDef[item]) { d.Columns = nil },
		"missing encode":          func(d *TableDef[item]) { d.Encode = nil },
		"unknown pk":              func(d *TableDef[item]) { d.PrimaryKey = "nope" },
		"unknown index column":    func(d *TableDef[item]) { d.Indexes = []IndexDef{{Columns: []string{"nope"}}} },
		"empty index":             func(d *TableDef[item]) { d.Indexes = []IndexDef{{}} },
		"autoinc without unique":  func(d *TableDef[item]) { d.PrimaryKey = ""; d.Indexes = nil },
		"autoinc without setter":  func(d *TableDef[item]) { d.SetAutoInc = nil },
		"schedule unknown column": func(d *TableDef[item]) { d.Schedule = &Schedule{Reducer: "r", AtColumn: "nope"} },
	}
	for name, mutate := range tests {
		t.Run(name, func(t *testing.T) {
			def := itemDef()
			mutate(&def)
			if _, err := buildTableSchema(def); err == nil {
				t.Fatal("expected an error")
			}
		})
	}
}

func TestIndexNameMatchesHostConvention(t *testing.T) {
	if got := IndexName("player", "team", "score"); got != "player_team_score_idx_btree" {
		t.Fatalf("IndexName = %q", got)
	}
}

func TestEncodeModuleDefStructure(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	NewTable(itemDef())
	ReducerNoArgs("ping", func(*ReducerContext) error { return nil })
	OnInit(func(*ReducerContext) error { return nil })

	got, err := encodeModuleDef()
	if err != nil {
		t.Fatal(err)
	}
	if len(got) == 0 || got[0] != rawModuleDefV10Tag {
		t.Fatalf("module def must start with the V10 tag, got % x", got[:1])
	}
	assertContains(t, got, "02000000"+hex.EncodeToString([]byte("id"))+"0d", "id column typed u64")
	assertContains(t, got, hex.EncodeToString([]byte("item_name_idx_btree")), "name index canonical name")
	assertContains(t, got, hex.EncodeToString([]byte("ping")), "reducer name")
	assertContains(t, got, hex.EncodeToString([]byte("init")), "lifecycle reducer name")
	if got[len(got)-2] != sectionCaseConversion || got[len(got)-1] != caseConversionNone {
		t.Fatalf("module def must end with the verbatim-names policy, got % x", got[len(got)-2:])
	}
}

func assertContains(t *testing.T, haystack []byte, needleHex, what string) {
	t.Helper()
	if !strings.Contains(hex.EncodeToString(haystack), needleHex) {
		t.Errorf("module def is missing %s (%s)", what, needleHex)
	}
}

func TestValidateRegistryRejectsDuplicates(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	NewTable(itemDef())
	NewTable(itemDef())
	if _, err := encodeModuleDef(); err == nil || !strings.Contains(err.Error(), "registered twice") {
		t.Fatalf("err = %v, want duplicate table error", err)
	}
}

func TestValidateRegistryRejectsScheduleWithoutReducer(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	def := itemDef()
	def.Schedule = &Schedule{Reducer: "missing", AtColumn: "name"}
	NewTable(def)
	if _, err := encodeModuleDef(); err == nil || !strings.Contains(err.Error(), "unknown reducer") {
		t.Fatalf("err = %v, want unknown reducer error", err)
	}
}

func TestDispatchDecodesArgumentsBeforeCallingReducer(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	called := false
	Reducer("greet", []Field{Col("name", String)},
		func(r *bsatn.Reader) string { return r.String() },
		func(_ *ReducerContext, name string) error {
			called = name == "bob"
			return nil
		})

	w := bsatn.NewWriter(8)
	w.String("bob")
	if err := dispatchReducer(0, &ReducerContext{}, w.Bytes()); err != nil || !called {
		t.Fatalf("dispatch = %v, called = %v", err, called)
	}

	called = false
	if err := dispatchReducer(0, &ReducerContext{}, []byte{9}); err == nil {
		t.Fatal("truncated arguments should fail")
	}
	trailing := append(append([]byte(nil), w.Bytes()...), 0xff)
	if err := dispatchReducer(0, &ReducerContext{}, trailing); err == nil {
		t.Fatal("trailing argument bytes should fail")
	}
	if called {
		t.Fatal("reducer ran despite bad arguments")
	}
}

func TestDispatchUnknownReducer(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	if err := dispatchReducer(3, &ReducerContext{}, nil); !errors.Is(err, errUnknownReducer) {
		t.Fatalf("err = %v, want errUnknownReducer", err)
	}
}

func TestCallReducerReportsErrorThroughSink(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	ReducerNoArgs("boom", func(*ReducerContext) error { return errors.New("kaboom") })
	ReducerNoArgs("fine", func(*ReducerContext) error { return nil })

	if code := callReducer(1, [4]uint64{}, 0, 0, 0, 0, 7); code != 0 {
		t.Fatalf("successful reducer returned %d", code)
	}
	if code := callReducer(0, [4]uint64{}, 0, 0, 0, 0, 7); code != int32(ErrHostCallFailure) {
		t.Fatalf("failing reducer returned %d, want %d", code, ErrHostCallFailure)
	}
	if got := string(host.sinks[7]); got != "kaboom" {
		t.Fatalf("error sink = %q, want kaboom", got)
	}
}

func TestCallReducerBuildsContext(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	var got ReducerContext
	ReducerNoArgs("ctx", func(ctx *ReducerContext) error { got = *ctx; return nil })

	callReducer(0, [4]uint64{0x0807060504030201, 0, 0, 0xff00000000000000}, 5, 0, 1234, 0, 1)
	if got.Sender[0] != 1 || got.Sender[7] != 8 || got.Sender[31] != 0xff {
		t.Fatalf("sender bytes wrong: % x", got.Sender[:])
	}
	if got.ConnectionID == nil || got.ConnectionID[0] != 5 {
		t.Fatalf("ConnectionID = %v, want first byte 5", got.ConnectionID)
	}
	if got.Timestamp != 1234 {
		t.Fatalf("Timestamp = %d, want 1234", got.Timestamp)
	}

	callReducer(0, [4]uint64{}, 0, 0, 0, 0, 1)
	if got.ConnectionID != nil {
		t.Fatal("all-zero connection id must map to nil")
	}
}

func TestCallReducerReadsArgumentsFromSource(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	var got uint32
	Reducer("n", []Field{Col("n", U32)},
		func(r *bsatn.Reader) uint32 { return r.U32() },
		func(_ *ReducerContext, n uint32) error { got = n; return nil })
	host.sources[9] = []byte{5, 0, 0, 0}

	if code := callReducer(0, [4]uint64{}, 0, 0, 0, 9, 1); code != 0 || got != 5 {
		t.Fatalf("code = %d, got = %d", code, got)
	}
	if code := callReducer(0, [4]uint64{}, 0, 0, 0, 404, 1); code == 0 {
		t.Fatal("an invalid args source must fail the call")
	}
}

func TestLifecycleReducerRegisteredOnce(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	OnInit(func(*ReducerContext) error { return nil })
	defer func() {
		if recover() == nil {
			t.Fatal("registering OnInit twice should panic")
		}
	}()
	OnInit(func(*ReducerContext) error { return nil })
}

func TestDescribeWritesModuleDefToSink(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	NewTable(itemDef())

	describe(3)
	if got := host.sinks[3]; len(got) == 0 || got[0] != rawModuleDefV10Tag {
		t.Fatalf("sink = % x, want a V10 module definition", got)
	}
}

func TestLogfFormatsMessage(t *testing.T) {
	host := newFakeHost()
	t.Cleanup(installFakeHost(host))
	Logf(LogInfo, "hello %s %d", "world", 3)
	if len(host.logs) != 1 || host.logs[0] != "hello world 3" {
		t.Fatalf("logs = %v", host.logs)
	}
}

func TestErrnoMessages(t *testing.T) {
	if msg := ErrNoSuchRow.Error(); !strings.Contains(msg, "no such row") && !strings.Contains(msg, "not found") {
		t.Fatalf("message = %q", msg)
	}
	if msg := Errno(999).Error(); !strings.Contains(msg, "999") {
		t.Fatalf("unknown errno message = %q", msg)
	}
}

func TestTypeEncoding(t *testing.T) {
	w := bsatn.NewWriter(32)
	Option(Array(U8)).encode(w)
	// Sum(1) tag, 2 variants: some(array(u8)), none(unit product).
	want := "01" + "02000000" +
		"00" + "04000000" + "736f6d65" + "03" + "07" + // some: array of u8
		"00" + "04000000" + "6e6f6e65" + "02" + "00000000" // none: empty product
	if got := hex.EncodeToString(w.Bytes()); got != want {
		t.Fatalf("encoding = %s, want %s", got, want)
	}
}
