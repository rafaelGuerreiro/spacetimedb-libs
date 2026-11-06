package bindings

import (
	"encoding/hex"
	"errors"
	"reflect"
	"strings"
	"testing"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// item matches the layout the fake host understands: a u64 id, then a string name.
type item struct {
	ID   uint64 `stdb:"primary_key,auto_inc"`
	Name string `stdb:"unique"`
}

// setup resets global state, declares the item table and installs a fake host.
func setup(t *testing.T) (*Table[item], *fakeHost) {
	t.Helper()
	resetRegistry()
	host := newFakeHost()
	restore := installFakeHost(host)
	t.Cleanup(func() {
		restore()
		resetRegistry()
	})
	return NewTable[item]("item", Public()), host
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

func TestUniqueIndexFindDelete(t *testing.T) {
	tbl, _ := setup(t)
	byName := Unique[string](tbl, "name")
	byID := Unique[uint64](tbl, "id")
	for _, n := range []string{"a", "b"} {
		if _, err := tbl.Insert(item{Name: n}); err != nil {
			t.Fatal(err)
		}
	}
	got, found, err := byName.Find("b")
	if err != nil || !found || got.ID != 2 {
		t.Fatalf("Find(b) = %v, %v, %v", got, found, err)
	}
	if _, found, _ := byID.Find(99); found {
		t.Fatal("Find(99) found a row")
	}
	n, err := byName.Delete("a")
	if err != nil || n != 1 {
		t.Fatalf("Delete(a) = %d, %v", n, err)
	}
	if count, _ := tbl.Count(); count != 1 {
		t.Fatalf("Count() = %d after delete, want 1", count)
	}
}

func TestUniqueIndexUpdateReplacesRow(t *testing.T) {
	tbl, _ := setup(t)
	byID := Unique[uint64](tbl, "id")
	if _, err := tbl.Insert(item{Name: "old"}); err != nil {
		t.Fatal(err)
	}
	if _, err := byID.Update(item{ID: 1, Name: "new"}); err != nil {
		t.Fatal(err)
	}
	got, _, _ := byID.Find(1)
	if got.Name != "new" {
		t.Fatalf("Name = %q, want new", got.Name)
	}
}

func TestUniqueIndexUpdateMissingRowReturnsNoSuchRow(t *testing.T) {
	tbl, _ := setup(t)
	_, err := Unique[uint64](tbl, "id").Update(item{ID: 7, Name: "ghost"})
	if !errors.Is(err, ErrNoSuchRow) {
		t.Fatalf("err = %v, want ErrNoSuchRow", err)
	}
}

type tagged struct {
	ID   uint64 `stdb:"primary_key"`
	Team string `stdb:"index"`
	Rank uint32
}

func TestFindFailsWhenIndexMatchesManyRows(t *testing.T) {
	tbl, host := setup(t)
	// Bypass uniqueness the way a non-unique index would allow.
	host.rows[1] = [][]byte{{1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0}, {2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0}}
	_, _, err := Unique[string](tbl, "name").Find("")
	if err == nil || !strings.Contains(err.Error(), "matched 2 rows") {
		t.Fatalf("err = %v, want a multiple-match error", err)
	}
}

func TestIndexHandlesPanicOnBadDeclarations(t *testing.T) {
	tbl, _ := setup(t)
	tests := map[string]func(){
		"undeclared index":    func() { Unique[uint64](tbl, "nope") },
		"wrong key type":      func() { Unique[string](tbl, "id") },
		"several for one col": func() { Unique[uint64](tbl, "id", "name") },
	}
	for name, fn := range tests {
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

func TestBTreeHandleAllowedOnUniqueIndex(t *testing.T) {
	tbl, _ := setup(t)
	BTree[string](tbl, "name") // a unique index is also a valid BTree index
}

func TestBTreeRequiresDeclaredIndex(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	tbl := NewTable[tagged]("tagged")
	_ = BTree[string](tbl, "team") // declared via the `index` tag
	defer func() {
		if recover() == nil {
			t.Fatal("BTree on an undeclared column index should panic")
		}
	}()
	BTree[uint32](tbl, "rank")
}

func TestMultiColumnIndexKeyIsAStruct(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	tbl := NewTable[tagged]("tagged", WithUniqueIndex("team", "rank"))
	type teamRank struct {
		Team string
		Rank uint32
	}
	_ = Unique[teamRank](tbl, "team", "rank")
	defer func() {
		if recover() == nil {
			t.Fatal("a key struct with the wrong field types should panic")
		}
	}()
	type wrong struct {
		Team string
		Rank string
	}
	Unique[wrong](tbl, "team", "rank")
}

func TestNewTableRejectsInvalidDeclarations(t *testing.T) {
	type noExported struct{ a int }
	type badType struct{ N int }
	type unknownOpt struct {
		ID uint64 `stdb:"primary_kee"`
	}
	type twoPK struct {
		A uint64 `stdb:"primary_key"`
		B uint64 `stdb:"primary_key"`
	}
	type autoNoUnique struct {
		ID uint64 `stdb:"auto_inc"`
	}
	type noScheduleCol struct{ ID uint64 }
	tests := map[string]func() error{
		"empty name":          func() error { _, _, err := buildTableSchema(reflect.TypeFor[item](), "", nil); return err },
		"not a struct":        func() error { _, _, err := buildTableSchema(reflect.TypeFor[int](), "t", nil); return err },
		"no exported fields":  func() error { _, _, err := buildTableSchema(reflect.TypeFor[noExported](), "t", nil); return err },
		"unsupported type":    func() error { _, _, err := buildTableSchema(reflect.TypeFor[badType](), "t", nil); return err },
		"unknown tag option":  func() error { _, _, err := buildTableSchema(reflect.TypeFor[unknownOpt](), "t", nil); return err },
		"two primary keys":    func() error { _, _, err := buildTableSchema(reflect.TypeFor[twoPK](), "t", nil); return err },
		"auto_inc w/o unique": func() error { _, _, err := buildTableSchema(reflect.TypeFor[autoNoUnique](), "t", nil); return err },
		"unknown index col": func() error {
			_, _, err := buildTableSchema(reflect.TypeFor[item](), "t", []TableOption{WithIndex("nope")})
			return err
		},
		"schedule without column": func() error {
			_, _, err := buildTableSchema(reflect.TypeFor[noScheduleCol](), "t", []TableOption{ScheduledBy("r")})
			return err
		},
	}
	for name, fn := range tests {
		t.Run(name, func(t *testing.T) {
			if err := fn(); err == nil {
				t.Fatal("expected an error")
			}
		})
	}
}

func TestNewTablePanicsOnInvalidDeclaration(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	defer func() {
		if recover() == nil {
			t.Fatal("expected a panic")
		}
	}()
	NewTable[item]("")
}

func TestTagsBecomeIndexesAndKeys(t *testing.T) {
	s, _, err := buildTableSchema(reflect.TypeFor[tagged](), "tagged", []TableOption{WithIndex("rank", "team")})
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, idx := range s.indexes {
		names = append(names, idx.name)
	}
	if strings.Join(names, ",") != "tagged_id_idx_btree,tagged_team_idx_btree,tagged_rank_team_idx_btree" {
		t.Fatalf("indexes = %v", names)
	}
	if s.primaryKey != 0 || !s.indexes[0].unique || s.indexes[1].unique {
		t.Fatalf("primary key or uniqueness wrong: %+v", s)
	}
}

func TestIndexNameMatchesHostConvention(t *testing.T) {
	if got := IndexName("player", "team", "score"); got != "player_team_score_idx_btree" {
		t.Fatalf("IndexName = %q", got)
	}
}

type schedRow struct {
	ID uint64 `stdb:"primary_key,auto_inc"`
	At bsatn.ScheduleAt
}

func TestScheduledTableDetectsScheduleColumn(t *testing.T) {
	s, _, err := buildTableSchema(reflect.TypeFor[schedRow](), "sched", []TableOption{ScheduledBy("run")})
	if err != nil {
		t.Fatal(err)
	}
	if s.schedule == nil || s.schedule.column != 1 || s.schedule.reducer != "run" {
		t.Fatalf("schedule = %+v", s.schedule)
	}
}

func TestEncodeModuleDefStructure(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	NewTable[item]("item")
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
	NewTable[item]("item")
	NewTable[item]("item")
	if _, err := encodeModuleDef(); err == nil || !strings.Contains(err.Error(), "registered twice") {
		t.Fatalf("err = %v, want duplicate table error", err)
	}
}

func TestValidateRegistryRejectsScheduleWithoutReducer(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	NewTable[schedRow]("sched", ScheduledBy("missing"))
	if _, err := encodeModuleDef(); err == nil || !strings.Contains(err.Error(), "unknown reducer") {
		t.Fatalf("err = %v, want unknown reducer error", err)
	}
}

type greet struct{ Name string }

func TestDispatchDecodesArgumentsBeforeCallingReducer(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	called := false
	Reducer("greet", func(_ *ReducerContext, a greet) error {
		called = a.Name == "bob"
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

func TestReducerParamsComeFromStructFields(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	type args struct {
		UserID uint64
		Note   *string `stdb:"name=memo"`
	}
	Reducer("note", func(*ReducerContext, args) error { return nil })
	params := registry.reducers[0].params
	if len(params) != 2 || params[0].name != "user_id" || params[1].name != "memo" || params[1].typ.kind != kindSum {
		t.Fatalf("params = %+v", params)
	}
}

func TestReducerPanicsOnNonStructArguments(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	defer func() {
		if recover() == nil {
			t.Fatal("expected a panic")
		}
	}()
	Reducer("bad", func(*ReducerContext, string) error { return nil })
}

func TestScheduledReducerRejectsOtherCallers(t *testing.T) {
	resetRegistry()
	host := newFakeHost()
	host.identity = [32]byte{7}
	t.Cleanup(installFakeHost(host))
	t.Cleanup(resetRegistry)
	tbl := NewTable[schedRow]("sched", ScheduledBy("run"))
	var ran bool
	ScheduledReducer("run", tbl, func(*ReducerContext, schedRow) error { ran = true; return nil })

	if p := registry.reducers[0].params; len(p) != 1 || p[0].typ.kind != kindRef || p[0].name != "arg" {
		t.Fatalf("scheduled reducer must take the table row by reference, got %+v", p)
	}
	row, _ := bsatn.Marshal(schedRow{})

	if err := dispatchReducer(0, &ReducerContext{Sender: bsatn.Identity{1}}, row); err == nil || ran {
		t.Fatalf("a client caller must be rejected, err = %v, ran = %v", err, ran)
	}
	if err := dispatchReducer(0, &ReducerContext{Sender: bsatn.Identity{7}}, row); err != nil || !ran {
		t.Fatalf("the module itself must be accepted, err = %v, ran = %v", err, ran)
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
	type args struct{ N uint32 }
	var got uint32
	Reducer("n", func(_ *ReducerContext, a args) error { got = a.N; return nil })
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
	NewTable[item]("item")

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
	if msg := ErrNoSuchRow.Error(); !strings.Contains(msg, "not found") {
		t.Fatalf("message = %q", msg)
	}
	if msg := Errno(999).Error(); !strings.Contains(msg, "999") {
		t.Fatalf("unknown errno message = %q", msg)
	}
}

func TestTypeDerivation(t *testing.T) {
	type row struct {
		Bytes []byte
		Opt   *string
		When  bsatn.Timestamp
	}
	resetRegistry()
	t.Cleanup(resetRegistry)
	typ, err := productOf(reflect.TypeFor[row]())
	if err != nil {
		t.Fatal(err)
	}
	w := bsatn.NewWriter(64)
	typ.encode(w)
	got := hex.EncodeToString(w.Bytes())
	want := "02" + "03000000" + // product, 3 fields
		"00" + "05000000" + hex.EncodeToString([]byte("bytes")) + "03" + "07" + // array of u8
		"00" + "03000000" + hex.EncodeToString([]byte("opt")) + "01" + "02000000" + // option: sum, 2 variants
		"00" + "04000000" + hex.EncodeToString([]byte("some")) + "04" + // some: string
		"00" + "04000000" + hex.EncodeToString([]byte("none")) + "02" + "00000000" + // none: unit
		"00" + "04000000" + hex.EncodeToString([]byte("when")) + "02" + "01000000" + // timestamp product
		"00" + "25000000" + hex.EncodeToString([]byte("__timestamp_micros_since_unix_epoch__")) + "0c"
	if got != want {
		t.Fatalf("encoding = %s\n want     = %s", got, want)
	}
}

func TestTypeDerivationRejectsUnsupported(t *testing.T) {
	type bad struct{ N int }
	if _, err := typeOf(reflect.TypeFor[bad]()); err == nil {
		t.Fatal("expected an error for int")
	}
}

func fillItems(t *testing.T, tbl *Table[item], names ...string) {
	t.Helper()
	for _, n := range names {
		if _, err := tbl.Insert(item{Name: n}); err != nil {
			t.Fatal(err)
		}
	}
}

func ids(rows []item) []uint64 {
	out := make([]uint64, len(rows))
	for i, r := range rows {
		out[i] = r.ID
	}
	return out
}

func TestRangeBounds(t *testing.T) {
	tbl, _ := setup(t)
	byID := Unique[uint64](tbl, "id")
	fillItems(t, tbl, "a", "b", "c", "d", "e") // ids 1..5

	tests := []struct {
		name         string
		lower, upper Bound[uint64]
		want         []uint64
	}{
		{"inclusive both", Included(uint64(2)), Included(uint64(4)), []uint64{2, 3, 4}},
		{"exclusive both", Excluded(uint64(2)), Excluded(uint64(4)), []uint64{3}},
		{"open upper", Included(uint64(4)), Unbounded[uint64](), []uint64{4, 5}},
		{"open lower", Unbounded[uint64](), Excluded(uint64(3)), []uint64{1, 2}},
		{"everything", Unbounded[uint64](), Unbounded[uint64](), []uint64{1, 2, 3, 4, 5}},
		{"empty", Included(uint64(9)), Unbounded[uint64](), []uint64{}},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			rows, err := byID.Range(tc.lower, tc.upper)
			if err != nil {
				t.Fatal(err)
			}
			if got := ids(rows); !reflect.DeepEqual(got, tc.want) && !(len(got) == 0 && len(tc.want) == 0) {
				t.Fatalf("ids = %v, want %v", got, tc.want)
			}
		})
	}
}

func TestDeleteRange(t *testing.T) {
	tbl, _ := setup(t)
	byID := Unique[uint64](tbl, "id")
	fillItems(t, tbl, "a", "b", "c", "d")
	n, err := byID.DeleteRange(Included(uint64(2)), Included(uint64(3)))
	if err != nil || n != 2 {
		t.Fatalf("DeleteRange = %d, %v", n, err)
	}
	rows, _ := tbl.All()
	if got := ids(rows); !reflect.DeepEqual(got, []uint64{1, 4}) {
		t.Fatalf("remaining = %v", got)
	}
}

type ranked struct {
	ID   uint64 `stdb:"primary_key"`
	Team string
	Rank uint32
}

func TestScanValidatesPrefixAndRangeTypes(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	tbl := NewTable[ranked]("ranked", WithIndex("team", "rank"))
	type teamRank struct {
		Team string
		Rank uint32
	}
	idx := BTree[teamRank](tbl, "team", "rank")
	type team struct{ Team string }

	// Valid shapes reach the host, which is unavailable here: they must fail there, not in validation.
	for name, fn := range map[string]func() (err error){
		"valid prefix": func() error {
			_, err := buildRange(idx.h.layout(), team{"red"}, Included(uint32(1)), Unbounded[uint32]())
			return err
		},
		"empty prefix": func() error {
			_, err := buildRange(idx.h.layout(), struct{}{}, Included("a"), Unbounded[string]())
			return err
		},
	} {
		if err := fn(); err != nil {
			t.Errorf("%s: unexpected error %v", name, err)
		}
	}
	bad := map[string]func() error{
		"wrong range type": func() error {
			_, err := buildRange(idx.h.layout(), team{"red"}, Included("x"), Unbounded[string]())
			return err
		},
		"wrong prefix type": func() error {
			type wrong struct{ Team uint32 }
			_, err := buildRange(idx.h.layout(), wrong{1}, Included(uint32(1)), Unbounded[uint32]())
			return err
		},
		"prefix too long": func() error {
			_, err := buildRange(idx.h.layout(), teamRank{"red", 1}, Included(uint32(1)), Unbounded[uint32]())
			return err
		},
		"prefix not a struct": func() error {
			_, err := buildRange(idx.h.layout(), "red", Included(uint32(1)), Unbounded[uint32]())
			return err
		},
	}
	for name, fn := range bad {
		if err := fn(); err == nil {
			t.Errorf("%s: expected an error", name)
		}
	}
}

func TestBuildRangeEncodesBoundsAndPrefix(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	tbl := NewTable[ranked]("ranked", WithIndex("team", "rank"))
	type teamRank struct {
		Team string
		Rank uint32
	}
	type team struct{ Team string }
	idx := BTree[teamRank](tbl, "team", "rank")
	a, err := buildRange(idx.h.layout(), team{"r"}, Excluded(uint32(7)), Unbounded[uint32]())
	if err != nil {
		t.Fatal(err)
	}
	if a.prefixElems != 1 || !reflect.DeepEqual(a.prefix, []byte{1, 0, 0, 0, 'r'}) ||
		!reflect.DeepEqual(a.lower, []byte{1, 7, 0, 0, 0}) || !reflect.DeepEqual(a.upper, []byte{2}) {
		t.Fatalf("args = %+v", a)
	}
}

type level uint8

var _ = bsatn.RegisterEnum[level]("Low", "High")

func TestEnumsBecomeNamedSums(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	typ, err := typeOf(reflect.TypeFor[level]())
	if err != nil {
		t.Fatal(err)
	}
	if typ.kind != kindRef || len(registry.typespace) != 1 || registry.typespace[0].name != "level" {
		t.Fatalf("an enum must become a named typespace entry, got %+v / %+v", typ, registry.typespace)
	}
	w := bsatn.NewWriter(32)
	registry.typespace[0].typ.encode(w)
	want := "01" + "02000000" + // sum, 2 variants
		"00" + "03000000" + hex.EncodeToString([]byte("Low")) + "02" + "00000000" +
		"00" + "04000000" + hex.EncodeToString([]byte("High")) + "02" + "00000000"
	if got := hex.EncodeToString(w.Bytes()); got != want {
		t.Fatalf("encoding = %s\n want     = %s", got, want)
	}
}

type payload interface{ isPayload() }
type ping struct{ N uint32 }
type pong struct{}

func (ping) isPayload() {}
func (pong) isPayload() {}

var _ = bsatn.RegisterSum[payload](bsatn.Variant[ping]("Ping"), bsatn.Variant[pong]("Pong"))

func TestSumVariantsAreNamedRefs(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	typ, err := typeOf(reflect.TypeFor[payload]())
	if err != nil || typ.kind != kindRef {
		t.Fatalf("typeOf = %+v, %v", typ, err)
	}
	var names []string
	for _, e := range registry.typespace {
		names = append(names, e.name)
	}
	if strings.Join(names, ",") != "ping,pong,payload" {
		t.Fatalf("typespace = %v, want variant structs before the sum", names)
	}
	body := registry.typespace[2].typ
	if body.kind != kindSum || body.fields[0].name != "Ping" || body.fields[0].typ.kind != kindRef {
		t.Fatalf("sum body = %+v", body)
	}
}

func TestNestedStructsAreSharedNamedTypes(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	type point struct{ X, Y int32 }
	type segment struct{ From, To point }
	if _, err := typeOf(reflect.TypeFor[segment]()); err != nil {
		t.Fatal(err)
	}
	if len(registry.typespace) != 2 || registry.typespace[0].name != "point" || registry.typespace[1].name != "segment" {
		t.Fatalf("typespace = %+v, want one shared point entry then segment", registry.typespace)
	}
}

func TestNamedRefRejectsAnonymousAndClashingTypes(t *testing.T) {
	resetRegistry()
	t.Cleanup(resetRegistry)
	if _, err := namedRef(reflect.TypeOf(struct{ A uint8 }{})); err == nil || !strings.Contains(err.Error(), "no name") {
		t.Fatalf("anonymous struct: %v", err)
	}
	type clash struct{ A uint8 }
	if _, err := namedRef(reflect.TypeFor[clash]()); err != nil {
		t.Fatal(err)
	}
	other := func() reflect.Type { type clash struct{ B uint16 }; return reflect.TypeFor[clash]() }()
	if _, err := namedRef(other); err == nil || !strings.Contains(err.Error(), "both named") {
		t.Fatalf("clashing names: %v", err)
	}
}

func TestScanInfersTypesAndRunsThroughTheHost(t *testing.T) {
	tbl, _ := setup(t)
	fillItems(t, tbl, "a", "b", "c")
	idx := BTree[uint64](tbl, "id")
	rows, err := Scan(idx, struct{}{}, Excluded(uint64(1)), Unbounded[uint64]())
	if err != nil || !reflect.DeepEqual(ids(rows), []uint64{2, 3}) {
		t.Fatalf("Scan = %v, %v", ids(rows), err)
	}
	n, err := DeleteScan(idx, struct{}{}, Included(uint64(3)), Unbounded[uint64]())
	if err != nil || n != 1 {
		t.Fatalf("DeleteScan = %d, %v", n, err)
	}
	if _, err := Scan(idx, struct{}{}, Included("x"), Unbounded[string]()); err == nil {
		t.Fatal("a range of the wrong type must fail before reaching the host")
	}
}
