package bindings

import (
	"errors"
	"fmt"
	"reflect"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// Struct tag options on row fields, e.g. `stdb:"primary_key,auto_inc"`:
//
//	primary_key   the primary key; implies a unique index
//	unique        a unique index on this column
//	index         a BTree index on this column
//	auto_inc      the host fills the column when it is zero on insert (needs primary_key or unique)
//	name=foo      column name, instead of the snake_case Go field name
//	-             skip the field
const (
	optPrimaryKey = "primary_key"
	optUnique     = "unique"
	optIndex      = "index"
	optAutoInc    = "auto_inc"
)

// TableOption configures NewTable.
type TableOption func(*tableConfig)

type tableConfig struct {
	public     bool
	extra      []IndexDef
	scheduleBy string
}

// IndexDef declares an index over one or more columns, named as in the row struct's
// column names (snake_case Go names unless overridden with `name=`).
type IndexDef struct {
	Columns []string
	Unique  bool
}

// Public lets any client subscribe to the table. Tables are private by default.
func Public() TableOption { return func(c *tableConfig) { c.public = true } }

// WithIndex adds a BTree index over columns, for multi-column indexes.
// Single-column indexes are easier to declare with the `index` struct tag.
func WithIndex(columns ...string) TableOption {
	return func(c *tableConfig) { c.extra = append(c.extra, IndexDef{Columns: columns}) }
}

// WithUniqueIndex adds a unique BTree index over columns.
func WithUniqueIndex(columns ...string) TableOption {
	return func(c *tableConfig) { c.extra = append(c.extra, IndexDef{Columns: columns, Unique: true}) }
}

// ScheduledBy makes the table a schedule queue: the host runs reducer when a row's
// bsatn.ScheduleAt column comes due. The row struct needs exactly one such column.
// Register the reducer with ScheduledReducer.
func ScheduledBy(reducer string) TableOption {
	return func(c *tableConfig) { c.scheduleBy = reducer }
}

// tableSchema is the type-erased part of a table the module definition needs.
type tableSchema struct {
	name       string
	public     bool
	columns    []algField
	primaryKey int // column index, or -1
	autoInc    int // column index, or -1
	indexes    []indexSchema
	schedule   *scheduleSchema
	typeRef    uint32 // position of the row type in the module typespace
}

type scheduleSchema struct {
	reducer string
	column  int
}

type indexSchema struct {
	columns []int
	unique  bool
	name    string // canonical name used with index_id_from_name
}

// Table is a typed handle to a table declared with NewTable.
type Table[T any] struct {
	schema       *tableSchema
	fields       []bsatn.FieldInfo
	autoIncField int // position in fields, or -1
	id           tableID
	idOK         bool
}

// NewTable declares a table whose rows are the exported fields of struct T, in order,
// and returns its handle. Call it from a package-level var initializer or init function.
// An invalid declaration panics, because the module must not publish with a broken schema.
//
//	type Player struct {
//		ID   uint64 `stdb:"primary_key,auto_inc"`
//		Name string `stdb:"unique"`
//	}
//	var players = bindings.NewTable[Player]("player", bindings.Public())
func NewTable[T any](name string, opts ...TableOption) *Table[T] {
	schema, fields, err := buildTableSchema(reflect.TypeFor[T](), name, opts)
	if err != nil {
		panic(err.Error())
	}
	t := &Table[T]{schema: schema, fields: fields, autoIncField: -1}
	if schema.autoInc >= 0 {
		t.autoIncField = schema.autoInc
	}
	ref, err := namedRef(reflect.TypeFor[T]())
	if err != nil {
		panic(fmt.Sprintf("spacetimedb: table %q: %s", name, err))
	}
	schema.typeRef = ref
	registry.tables = append(registry.tables, schema)
	return t
}

func buildTableSchema(rowType reflect.Type, name string, opts []TableOption) (*tableSchema, []bsatn.FieldInfo, error) {
	if name == "" {
		return nil, nil, errors.New("spacetimedb: table name must not be empty")
	}
	if rowType.Kind() != reflect.Struct {
		return nil, nil, fmt.Errorf("spacetimedb: table %q row type %s must be a struct", name, rowType)
	}
	var cfg tableConfig
	for _, opt := range opts {
		opt(&cfg)
	}
	fields := bsatn.StructFields(rowType)
	if len(fields) == 0 {
		return nil, nil, fmt.Errorf("spacetimedb: table %q row type %s has no exported fields", name, rowType)
	}
	s := &tableSchema{name: name, public: cfg.public, primaryKey: -1, autoInc: -1}
	for _, f := range fields {
		ft, err := typeOf(f.Type)
		if err != nil {
			return nil, nil, fmt.Errorf("spacetimedb: table %q column %q: %w", name, f.Name, err)
		}
		s.columns = append(s.columns, algField{name: f.Name, typ: ft})
	}

	defs, err := indexDefsFromTags(name, fields)
	if err != nil {
		return nil, nil, err
	}
	for i, f := range fields {
		if f.Has(optPrimaryKey) {
			if s.primaryKey >= 0 {
				return nil, nil, fmt.Errorf("spacetimedb: table %q has more than one primary_key column", name)
			}
			s.primaryKey = i
		}
	}
	defs = append(defs, cfg.extra...)
	if err := s.addIndexes(defs); err != nil {
		return nil, nil, err
	}
	if err := s.setAutoInc(fields); err != nil {
		return nil, nil, err
	}
	if err := s.setSchedule(fields, cfg.scheduleBy); err != nil {
		return nil, nil, err
	}
	return s, fields, nil
}

func indexDefsFromTags(table string, fields []bsatn.FieldInfo) ([]IndexDef, error) {
	var defs []IndexDef
	for _, f := range fields {
		unique := f.Has(optUnique) || f.Has(optPrimaryKey)
		switch {
		case unique:
			defs = append(defs, IndexDef{Columns: []string{f.Name}, Unique: true})
		case f.Has(optIndex):
			defs = append(defs, IndexDef{Columns: []string{f.Name}})
		}
		for _, o := range f.Options {
			switch o {
			case optPrimaryKey, optUnique, optIndex, optAutoInc:
			default:
				return nil, fmt.Errorf("spacetimedb: table %q column %q has unknown stdb tag option %q", table, f.Name, o)
			}
		}
	}
	return defs, nil
}

func (s *tableSchema) columnIndex(name string) (int, error) {
	for i, c := range s.columns {
		if c.name == name {
			return i, nil
		}
	}
	return 0, fmt.Errorf("spacetimedb: table %q has no column %q", s.name, name)
}

func (s *tableSchema) addIndexes(defs []IndexDef) error {
	for _, d := range defs {
		if len(d.Columns) == 0 {
			return fmt.Errorf("spacetimedb: table %q has an index with no columns", s.name)
		}
		cols := make([]int, len(d.Columns))
		for i, n := range d.Columns {
			c, err := s.columnIndex(n)
			if err != nil {
				return err
			}
			cols[i] = c
		}
		name := IndexName(s.name, d.Columns...)
		if existing := s.findIndex(name); existing != nil {
			existing.unique = existing.unique || d.Unique
			continue
		}
		s.indexes = append(s.indexes, indexSchema{columns: cols, unique: d.Unique, name: name})
	}
	return nil
}

func (s *tableSchema) findIndex(name string) *indexSchema {
	for i := range s.indexes {
		if s.indexes[i].name == name {
			return &s.indexes[i]
		}
	}
	return nil
}

func (s *tableSchema) setAutoInc(fields []bsatn.FieldInfo) error {
	for i, f := range fields {
		if !f.Has(optAutoInc) {
			continue
		}
		if s.autoInc >= 0 {
			return fmt.Errorf("spacetimedb: table %q has more than one auto_inc column", s.name)
		}
		if !s.hasUniqueIndexOn(i) {
			return fmt.Errorf("spacetimedb: auto_inc column %q of table %q must also be primary_key or unique", f.Name, s.name)
		}
		s.autoInc = i
	}
	return nil
}

func (s *tableSchema) hasUniqueIndexOn(col int) bool {
	for _, idx := range s.indexes {
		if idx.unique && len(idx.columns) == 1 && idx.columns[0] == col {
			return true
		}
	}
	return false
}

func (s *tableSchema) setSchedule(fields []bsatn.FieldInfo, reducer string) error {
	if reducer == "" {
		return nil
	}
	at := reflect.TypeFor[bsatn.ScheduleAt]()
	col := -1
	for i, f := range fields {
		if f.Type != at {
			continue
		}
		if col >= 0 {
			return fmt.Errorf("spacetimedb: scheduled table %q has more than one bsatn.ScheduleAt column", s.name)
		}
		col = i
	}
	if col < 0 {
		return fmt.Errorf("spacetimedb: scheduled table %q needs a bsatn.ScheduleAt column", s.name)
	}
	s.schedule = &scheduleSchema{reducer: reducer, column: col}
	return nil
}

func (t *tableSchema) encode(w *bsatn.Writer, typeRef uint32) {
	w.String(t.name)
	w.U32(typeRef)

	if t.primaryKey >= 0 {
		w.ArrayLen(1)
		w.U16(uint16(t.primaryKey))
	} else {
		w.ArrayLen(0)
	}

	w.ArrayLen(len(t.indexes))
	for _, idx := range t.indexes {
		w.Some()
		w.String(idx.name) // source_name
		w.Some()
		w.String(idx.name) // accessor_name
		w.Tag(indexAlgorithmBTree)
		writeColList(w, idx.columns)
	}

	var unique []indexSchema
	for _, idx := range t.indexes {
		if idx.unique {
			unique = append(unique, idx)
		}
	}
	w.ArrayLen(len(unique))
	for _, idx := range unique {
		w.None() // source_name
		w.Tag(constraintUnique)
		writeColList(w, idx.columns)
	}

	if t.autoInc >= 0 {
		w.ArrayLen(1)
		w.None() // source_name
		w.U16(uint16(t.autoInc))
		w.None() // start
		w.None() // min_value
		w.None() // max_value
		w.I128(bsatn.I128{Lo: 1})
	} else {
		w.ArrayLen(0)
	}

	w.Tag(tableTypeUser)
	if t.public {
		w.Tag(tableAccessPublic)
	} else {
		w.Tag(tableAccessPriv)
	}
	w.ArrayLen(0) // default_values
	w.Bool(false) // is_event
}

func writeColList(w *bsatn.Writer, cols []int) {
	w.ArrayLen(len(cols))
	for _, c := range cols {
		w.U16(uint16(c))
	}
}

// IndexName returns the canonical name SpacetimeDB gives a BTree index.
func IndexName(table string, columns ...string) string {
	name := table + "_"
	for i, c := range columns {
		if i > 0 {
			name += "_"
		}
		name += c
	}
	return name + "_idx_btree"
}

// Name returns the table name.
func (t *Table[T]) Name() string { return t.schema.name }

func (t *Table[T]) tableID() (tableID, error) {
	if t.idOK {
		return t.id, nil
	}
	id, err := sys.tableIDFromName(t.schema.name)
	if err != nil {
		return 0, fmt.Errorf("spacetimedb: look up table %q: %w", t.schema.name, err)
	}
	t.id, t.idOK = id, true
	return id, nil
}

// Insert adds row and returns it as stored, with the auto_inc column populated.
// A violated unique constraint returns an error matching ErrUniqueAlreadyExists.
func (t *Table[T]) Insert(row T) (T, error) {
	var zero T
	id, err := t.tableID()
	if err != nil {
		return zero, err
	}
	encoded, err := bsatn.Marshal(row)
	if err != nil {
		return zero, fmt.Errorf("spacetimedb: encode row for %q: %w", t.schema.name, err)
	}
	generated, err := sys.insert(id, encoded)
	if err != nil {
		return zero, fmt.Errorf("spacetimedb: insert into %q: %w", t.schema.name, err)
	}
	return t.applyGenerated(row, generated)
}

// applyGenerated stores host-generated sequence values into row. For inserts and
// updates the host writes back only those values, not the whole row, and none at all
// when the auto_inc column already held a value.
func (t *Table[T]) applyGenerated(row T, generated []byte) (T, error) {
	r := bsatn.NewReader(generated)
	if t.autoIncField >= 0 && r.Remaining() > 0 {
		field := reflect.ValueOf(&row).Elem().Field(t.fields[t.autoIncField].Index)
		if err := bsatn.DecodeValue(r, field); err != nil {
			var zero T
			return zero, fmt.Errorf("spacetimedb: read generated column of %q: %w", t.schema.name, err)
		}
	}
	r.ExpectEOF()
	if err := r.Err(); err != nil {
		var zero T
		return zero, fmt.Errorf("spacetimedb: read generated columns of %q: %w", t.schema.name, err)
	}
	return row, nil
}

// All returns every row in the table.
func (t *Table[T]) All() ([]T, error) {
	id, err := t.tableID()
	if err != nil {
		return nil, err
	}
	data, err := sys.scanTable(id)
	if err != nil {
		return nil, fmt.Errorf("spacetimedb: scan %q: %w", t.schema.name, err)
	}
	return t.decodeMany(data)
}

// Count returns the number of rows in the table.
func (t *Table[T]) Count() (uint64, error) {
	id, err := t.tableID()
	if err != nil {
		return 0, err
	}
	n, err := sys.rowCount(id)
	if err != nil {
		return 0, fmt.Errorf("spacetimedb: count %q: %w", t.schema.name, err)
	}
	return n, nil
}

func (t *Table[T]) decodeMany(data []byte) ([]T, error) {
	r := bsatn.NewReader(data)
	var rows []T
	for r.Remaining() > 0 {
		row, err := bsatn.Decode[T](r)
		if err != nil {
			return nil, fmt.Errorf("spacetimedb: decode row %d of %q: %w", len(rows), t.schema.name, err)
		}
		rows = append(rows, row)
	}
	return rows, nil
}
