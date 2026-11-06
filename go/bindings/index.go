package bindings

import (
	"fmt"
	"reflect"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// indexHandle is the part of an index handle shared by the unique and non-unique kinds.
type indexHandle[T, K any] struct {
	table  *Table[T]
	schema indexSchema
	id     indexID
	idOK   bool
}

// lookup finds the declared index on columns and checks that key type K matches them.
// For one column, K is that column's Go type. For several, K is a struct whose fields
// have the columns' types, in order.
func lookup[K, T any](t *Table[T], columns []string, wantUnique bool) (*indexHandle[T, K], error) {
	name := IndexName(t.schema.name, columns...)
	idx := t.schema.findIndex(name)
	if idx == nil {
		return nil, fmt.Errorf("spacetimedb: table %q has no index on columns %v; declare it with a struct tag or WithIndex", t.schema.name, columns)
	}
	if wantUnique && !idx.unique {
		return nil, fmt.Errorf("spacetimedb: index %q is not unique", name)
	}
	if err := checkKeyType(t.schema, idx, reflect.TypeFor[K]()); err != nil {
		return nil, fmt.Errorf("spacetimedb: index %q: %w", name, err)
	}
	return &indexHandle[T, K]{table: t, schema: *idx}, nil
}

func checkKeyType(s *tableSchema, idx *indexSchema, key reflect.Type) error {
	want := make([]algType, len(idx.columns))
	for i, c := range idx.columns {
		want[i] = s.columns[c].typ
	}
	if len(want) == 1 {
		got, err := typeOf(key)
		if err != nil {
			return err
		}
		if !got.equal(want[0]) {
			return fmt.Errorf("key type %s doesn't match column %q", key, s.columns[idx.columns[0]].name)
		}
		return nil
	}
	if key.Kind() != reflect.Struct {
		return fmt.Errorf("key type %s must be a struct with one field per column", key)
	}
	fields := bsatn.StructFields(key)
	if len(fields) != len(want) {
		return fmt.Errorf("key struct %s has %d fields, the index has %d columns", key, len(fields), len(want))
	}
	for i, f := range fields {
		got, err := typeOf(f.Type)
		if err != nil {
			return err
		}
		if !got.equal(want[i]) {
			return fmt.Errorf("key field %s doesn't match column %q", f.Name, s.columns[idx.columns[i]].name)
		}
	}
	return nil
}

func (h *indexHandle[T, K]) indexID() (indexID, error) {
	if h.idOK {
		return h.id, nil
	}
	id, err := sys.indexIDFromName(h.schema.name)
	if err != nil {
		return 0, fmt.Errorf("spacetimedb: look up index %q: %w", h.schema.name, err)
	}
	h.id, h.idOK = id, true
	return id, nil
}

func (h *indexHandle[T, K]) filter(key K) ([]T, error) {
	id, err := h.indexID()
	if err != nil {
		return nil, err
	}
	point, err := bsatn.Marshal(key)
	if err != nil {
		return nil, fmt.Errorf("spacetimedb: encode key for index %q: %w", h.schema.name, err)
	}
	data, err := sys.scanIndexPoint(id, point)
	if err != nil {
		return nil, fmt.Errorf("spacetimedb: scan index %q: %w", h.schema.name, err)
	}
	return h.table.decodeMany(data)
}

func (h *indexHandle[T, K]) delete(key K) (uint32, error) {
	id, err := h.indexID()
	if err != nil {
		return 0, err
	}
	point, err := bsatn.Marshal(key)
	if err != nil {
		return 0, fmt.Errorf("spacetimedb: encode key for index %q: %w", h.schema.name, err)
	}
	n, err := sys.deleteByIndexPoint(id, point)
	if err != nil {
		return 0, fmt.Errorf("spacetimedb: delete from index %q: %w", h.schema.name, err)
	}
	return n, nil
}

// Index is a handle to a non-unique BTree index, keyed by K.
type Index[T, K any] struct{ h *indexHandle[T, K] }

// BTree returns a handle to the index over columns, which must be declared with the
// `index` struct tag or WithIndex. K is the key type, see Unique. Like NewTable, it
// panics on a mismatch so a bad declaration stops the module from publishing.
//
//	byTeam := bindings.BTree[string](players, "team")
func BTree[K, T any](t *Table[T], columns ...string) *Index[T, K] {
	h, err := lookup[K](t, columns, false)
	if err != nil {
		panic(err.Error())
	}
	return &Index[T, K]{h: h}
}

// Filter returns all rows whose key equals key.
func (i *Index[T, K]) Filter(key K) ([]T, error) { return i.h.filter(key) }

// Delete removes all rows whose key equals key and returns how many were removed.
func (i *Index[T, K]) Delete(key K) (uint32, error) { return i.h.delete(key) }

// UniqueIndex is a handle to a unique BTree index, keyed by K.
type UniqueIndex[T, K any] struct{ h *indexHandle[T, K] }

// Unique returns a handle to the unique index over columns, which must be declared with
// the `unique` or `primary_key` struct tag or WithUniqueIndex. K is the key type: the
// column's Go type for one column, or a struct with one field per column for several.
//
//	byName := bindings.Unique[string](players, "name")
func Unique[K, T any](t *Table[T], columns ...string) *UniqueIndex[T, K] {
	h, err := lookup[K](t, columns, true)
	if err != nil {
		panic(err.Error())
	}
	return &UniqueIndex[T, K]{h: h}
}

// Find returns the row whose key equals key, and whether one exists.
func (u *UniqueIndex[T, K]) Find(key K) (T, bool, error) {
	var zero T
	rows, err := u.h.filter(key)
	if err != nil {
		return zero, false, err
	}
	switch len(rows) {
	case 0:
		return zero, false, nil
	case 1:
		return rows[0], true, nil
	default:
		return zero, false, fmt.Errorf("spacetimedb: unique index %q matched %d rows", u.h.schema.name, len(rows))
	}
}

// Delete removes the row whose key equals key and returns how many were removed (0 or 1).
func (u *UniqueIndex[T, K]) Delete(key K) (uint32, error) { return u.h.delete(key) }

// Update replaces the row that has the same key as row. It returns the stored row.
// It returns ErrNoSuchRow when no row matches.
func (u *UniqueIndex[T, K]) Update(row T) (T, error) {
	var zero T
	tid, err := u.h.table.tableID()
	if err != nil {
		return zero, err
	}
	id, err := u.h.indexID()
	if err != nil {
		return zero, err
	}
	encoded, err := bsatn.Marshal(row)
	if err != nil {
		return zero, fmt.Errorf("spacetimedb: encode row for %q: %w", u.h.table.schema.name, err)
	}
	generated, err := sys.update(tid, id, encoded)
	if err != nil {
		return zero, fmt.Errorf("spacetimedb: update %q via index %q: %w", u.h.table.schema.name, u.h.schema.name, err)
	}
	return u.h.table.applyGenerated(row, generated)
}
