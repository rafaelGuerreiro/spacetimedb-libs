package bindings

import (
	"errors"
	"fmt"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// Access controls who can read a table through client subscriptions.
type Access uint8

const (
	// Private tables are only visible to the module itself.
	Private Access = iota
	// Public tables can be subscribed to by any client.
	Public
)

// IndexDef declares a BTree index over one or more columns.
type IndexDef struct {
	// Columns are the indexed column names, in key order.
	Columns []string
	// Unique adds a unique constraint on the columns.
	Unique bool
}

// Schedule turns a table into a schedule queue: rows are inserted by the module,
// and the named reducer runs when the row's schedule column comes due.
type Schedule struct {
	// Reducer is the name of the reducer to run. It receives the row as its only argument.
	Reducer string
	// AtColumn is the column of type ScheduleAtType.
	AtColumn string
}

// TableDef declares a table and how to convert its rows.
type TableDef[T any] struct {
	// Name is the table name used verbatim by the host and clients. By convention it is snake_case.
	Name    string
	Access  Access
	Columns []Field
	// PrimaryKey optionally names the primary key column. It implies a unique index.
	PrimaryKey string
	// AutoInc optionally names an integer column the host fills when it is zero on insert.
	// The column must also be unique, for example by being the primary key.
	AutoInc string
	Indexes []IndexDef
	// Schedule optionally makes this a scheduled table.
	Schedule *Schedule
	// Encode writes row as BSATN, fields in Columns order.
	Encode func(w *bsatn.Writer, row T)
	// Decode reads one row. It must report failures through r, which the caller checks.
	Decode func(r *bsatn.Reader) T
	// SetAutoInc stores the value the host generated for the AutoInc column into row.
	// It reads exactly one value of the column's type from r. Required when AutoInc is set.
	SetAutoInc func(row *T, r *bsatn.Reader)
}

// tableSchema is the type-erased part of a table the module definition needs.
type tableSchema struct {
	name        string
	public      bool
	columns     []Field
	primaryKey  int // -1 when none
	autoInc     int // -1 when none
	indexes     []indexSchema
	schedule    *Schedule
	scheduleCol int
	typeRef     uint32 // position of the row type in the module typespace
}

type indexSchema struct {
	columns []int
	unique  bool
	name    string // canonical name used with index_id_from_name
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

// Table is a typed handle to a table declared with NewTable.
type Table[T any] struct {
	schema *tableSchema
	def    TableDef[T]
	id     tableID
	idOK   bool
}

// NewTable registers a table in the module definition and returns its handle.
// Call it from a package-level var initializer or init function.
// Invalid declarations panic, because they are programmer errors that must fail module publishing.
func NewTable[T any](def TableDef[T]) *Table[T] {
	schema, err := buildTableSchema(def)
	if err != nil {
		panic(err.Error())
	}
	schema.typeRef = uint32(len(registry.tables))
	registry.tables = append(registry.tables, schema)
	return &Table[T]{schema: schema, def: def}
}

func buildTableSchema[T any](def TableDef[T]) (*tableSchema, error) {
	if def.Name == "" {
		return nil, errors.New("spacetimedb: table name must not be empty")
	}
	if def.Encode == nil || def.Decode == nil {
		return nil, fmt.Errorf("spacetimedb: table %q needs Encode and Decode", def.Name)
	}
	if def.AutoInc != "" && def.SetAutoInc == nil {
		return nil, fmt.Errorf("spacetimedb: table %q has an AutoInc column and needs SetAutoInc", def.Name)
	}
	if len(def.Columns) == 0 {
		return nil, fmt.Errorf("spacetimedb: table %q needs at least one column", def.Name)
	}
	s := &tableSchema{
		name:        def.Name,
		public:      def.Access == Public,
		columns:     def.Columns,
		primaryKey:  -1,
		autoInc:     -1,
		schedule:    def.Schedule,
		scheduleCol: -1,
	}
	colIndex := func(name string) (int, error) {
		for i, c := range def.Columns {
			if c.Name == name {
				return i, nil
			}
		}
		return 0, fmt.Errorf("spacetimedb: table %q has no column %q", def.Name, name)
	}

	if def.PrimaryKey != "" {
		pk, err := colIndex(def.PrimaryKey)
		if err != nil {
			return nil, err
		}
		s.primaryKey = pk
		s.indexes = append(s.indexes, newIndexSchema(def.Name, []int{pk}, true, []string{def.PrimaryKey}))
	}
	for _, idx := range def.Indexes {
		cols, err := resolveColumns(colIndex, idx.Columns)
		if err != nil {
			return nil, err
		}
		s.indexes = append(s.indexes, newIndexSchema(def.Name, cols, idx.Unique, idx.Columns))
	}
	if def.AutoInc != "" {
		ai, err := colIndex(def.AutoInc)
		if err != nil {
			return nil, err
		}
		if !s.hasUniqueIndexOn(ai) {
			return nil, fmt.Errorf("spacetimedb: auto-increment column %q of table %q must have a unique index", def.AutoInc, def.Name)
		}
		s.autoInc = ai
	}
	if def.Schedule != nil {
		col, err := colIndex(def.Schedule.AtColumn)
		if err != nil {
			return nil, err
		}
		s.scheduleCol = col
	}
	return s, nil
}

func resolveColumns(colIndex func(string) (int, error), names []string) ([]int, error) {
	if len(names) == 0 {
		return nil, errors.New("spacetimedb: index needs at least one column")
	}
	cols := make([]int, len(names))
	for i, n := range names {
		c, err := colIndex(n)
		if err != nil {
			return nil, err
		}
		cols[i] = c
	}
	return cols, nil
}

func newIndexSchema(table string, cols []int, unique bool, names []string) indexSchema {
	return indexSchema{columns: cols, unique: unique, name: IndexName(table, names...)}
}

func (s *tableSchema) hasUniqueIndexOn(col int) bool {
	for _, idx := range s.indexes {
		if idx.unique && len(idx.columns) == 1 && idx.columns[0] == col {
			return true
		}
	}
	return false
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

// Insert adds row and returns it as stored, with the auto-increment column populated.
// A violated unique constraint returns an error matching ErrUniqueAlreadyExists.
func (t *Table[T]) Insert(row T) (T, error) {
	var zero T
	id, err := t.tableID()
	if err != nil {
		return zero, err
	}
	w := bsatn.NewWriter(64)
	t.def.Encode(w, row)
	generated, err := sys.insert(id, w.Bytes())
	if err != nil {
		return zero, fmt.Errorf("spacetimedb: insert into %q: %w", t.schema.name, err)
	}
	return t.applyGenerated(row, generated)
}

// applyGenerated merges host-generated sequence values into row. For inserts and
// updates the host writes back only those values, not the whole row, and none at all
// when the auto-increment column already held a value.
func (t *Table[T]) applyGenerated(row T, generated []byte) (T, error) {
	r := bsatn.NewReader(generated)
	// The host skips generation when the caller supplied a non-zero value, leaving nothing to read.
	if t.schema.autoInc >= 0 && r.Remaining() > 0 {
		t.def.SetAutoInc(&row, r)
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
		row := t.def.Decode(r)
		if err := r.Err(); err != nil {
			return nil, fmt.Errorf("spacetimedb: decode row %d of %q: %w", len(rows), t.schema.name, err)
		}
		rows = append(rows, row)
	}
	return rows, nil
}

// Index is a typed handle to a BTree index, keyed by K.
type Index[T, K any] struct {
	table     *Table[T]
	schema    indexSchema
	encodeKey func(w *bsatn.Writer, key K)
	id        indexID
	idOK      bool
}

// NewIndex returns a handle for an index declared in TableDef (or implied by PrimaryKey).
// columns must match the declaration exactly. encodeKey writes the key columns in order,
// without a length prefix.
func NewIndex[T, K any](table *Table[T], columns []string, encodeKey func(w *bsatn.Writer, key K)) *Index[T, K] {
	name := IndexName(table.schema.name, columns...)
	for _, idx := range table.schema.indexes {
		if idx.name == name {
			return &Index[T, K]{table: table, schema: idx, encodeKey: encodeKey}
		}
	}
	panic(fmt.Sprintf("spacetimedb: table %q has no index on columns %v", table.schema.name, columns))
}

func (i *Index[T, K]) indexID() (indexID, error) {
	if i.idOK {
		return i.id, nil
	}
	id, err := sys.indexIDFromName(i.schema.name)
	if err != nil {
		return 0, fmt.Errorf("spacetimedb: look up index %q: %w", i.schema.name, err)
	}
	i.id, i.idOK = id, true
	return id, nil
}

func (i *Index[T, K]) point(key K) []byte {
	w := bsatn.NewWriter(16)
	i.encodeKey(w, key)
	return w.Bytes()
}

// Filter returns all rows whose key equals key.
func (i *Index[T, K]) Filter(key K) ([]T, error) {
	id, err := i.indexID()
	if err != nil {
		return nil, err
	}
	data, err := sys.scanIndexPoint(id, i.point(key))
	if err != nil {
		return nil, fmt.Errorf("spacetimedb: scan index %q: %w", i.schema.name, err)
	}
	return i.table.decodeMany(data)
}

// Find returns the row whose key equals key, and whether one exists.
// It is meant for unique indexes and fails if more than one row matches.
func (i *Index[T, K]) Find(key K) (T, bool, error) {
	var zero T
	rows, err := i.Filter(key)
	if err != nil {
		return zero, false, err
	}
	switch len(rows) {
	case 0:
		return zero, false, nil
	case 1:
		return rows[0], true, nil
	default:
		return zero, false, fmt.Errorf("spacetimedb: index %q matched %d rows, expected at most one", i.schema.name, len(rows))
	}
}

// Delete removes all rows whose key equals key and returns how many were removed.
func (i *Index[T, K]) Delete(key K) (uint32, error) {
	id, err := i.indexID()
	if err != nil {
		return 0, err
	}
	n, err := sys.deleteByIndexPoint(id, i.point(key))
	if err != nil {
		return 0, fmt.Errorf("spacetimedb: delete from index %q: %w", i.schema.name, err)
	}
	return n, nil
}

// Update replaces the row that has the same key as row. The index must be unique.
// It returns ErrNoSuchRow when no row matches.
func (i *Index[T, K]) Update(row T) (T, error) {
	var zero T
	if !i.schema.unique {
		return zero, fmt.Errorf("spacetimedb: index %q is not unique, so it can't update rows", i.schema.name)
	}
	tid, err := i.table.tableID()
	if err != nil {
		return zero, err
	}
	id, err := i.indexID()
	if err != nil {
		return zero, err
	}
	w := bsatn.NewWriter(64)
	i.table.def.Encode(w, row)
	generated, err := sys.update(tid, id, w.Bytes())
	if err != nil {
		return zero, fmt.Errorf("spacetimedb: update %q via index %q: %w", i.table.schema.name, i.schema.name, err)
	}
	return i.table.applyGenerated(row, generated)
}

// RowType returns a reference to the table's row type, for use as a reducer parameter type.
// Scheduled reducers must declare their row argument this way.
func (t *Table[T]) RowType() Type { return Type{kind: kindRef, ref: t.schema.typeRef} }

// DecodeRow decodes one row from r. Check r.Err afterwards.
func (t *Table[T]) DecodeRow(r *bsatn.Reader) T { return t.def.Decode(r) }
