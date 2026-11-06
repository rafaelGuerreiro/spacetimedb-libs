package bindings

import (
	"bytes"
	"encoding/binary"
)

// fakeHost is an in-memory stand-in for the SpacetimeDB host. It models one
// table shape: rows start with a u64 id (auto-incremented when zero) followed by a
// BSATN string name. That is enough to cover insert write-back, unique indexes,
// point scans, updates and deletes without re-implementing the datastore.
type fakeHost struct {
	tableIDs map[string]tableID
	indexIDs map[string]indexID
	rows     map[tableID][][]byte
	nextID   uint64
	identity [32]byte
	inTx     bool
	txLog    []string

	sources map[uint32][]byte
	sinks   map[uint32][]byte
	logs    []string
}

const (
	fakeIDIndex   = "item_id_idx_btree"
	fakeNameIndex = "item_name_idx_btree"
)

func newFakeHost() *fakeHost {
	return &fakeHost{
		tableIDs: map[string]tableID{"item": 1},
		indexIDs: map[string]indexID{fakeIDIndex: 1, fakeNameIndex: 2},
		rows:     map[tableID][][]byte{},
		nextID:   1,
		sources:  map[uint32][]byte{},
		sinks:    map[uint32][]byte{},
	}
}

// installFakeHost swaps the package host and returns a restore function.
func installFakeHost(h *fakeHost) (restore func()) {
	prev := sys
	sys = h
	return func() { sys = prev }
}

func (h *fakeHost) tableIDFromName(name string) (tableID, error) {
	id, ok := h.tableIDs[name]
	if !ok {
		return 0, ErrNoSuchTable
	}
	return id, nil
}

func (h *fakeHost) indexIDFromName(name string) (indexID, error) {
	id, ok := h.indexIDs[name]
	if !ok {
		return 0, ErrNoSuchIndex
	}
	return id, nil
}

func fakeKey(index indexID, row []byte) []byte {
	if index == 1 {
		return row[:8]
	}
	return row[8:]
}

func (h *fakeHost) findRows(table tableID, index indexID, point []byte) []int {
	var found []int
	for i, row := range h.rows[table] {
		if bytes.Equal(fakeKey(index, row), point) {
			found = append(found, i)
		}
	}
	return found
}

func (h *fakeHost) insert(table tableID, row []byte) ([]byte, error) {
	stored := append([]byte(nil), row...)
	var generated []byte
	if binary.LittleEndian.Uint64(stored) == 0 {
		binary.LittleEndian.PutUint64(stored, h.nextID)
		generated = binary.LittleEndian.AppendUint64(nil, h.nextID)
		h.nextID++
	}
	for _, idx := range []indexID{1, 2} {
		if len(h.findRows(table, idx, fakeKey(idx, stored))) > 0 {
			return nil, ErrUniqueAlreadyExists
		}
	}
	h.rows[table] = append(h.rows[table], stored)
	return generated, nil
}

func (h *fakeHost) update(table tableID, index indexID, row []byte) ([]byte, error) {
	found := h.findRows(table, index, fakeKey(index, row))
	if len(found) == 0 {
		return nil, ErrNoSuchRow
	}
	h.rows[table][found[0]] = append([]byte(nil), row...)
	return nil, nil
}

func (h *fakeHost) scanTable(table tableID) ([]byte, error) {
	return bytes.Join(h.rows[table], nil), nil
}

func (h *fakeHost) scanIndexPoint(index indexID, point []byte) ([]byte, error) {
	var out []byte
	for _, i := range h.findRows(1, index, point) {
		out = append(out, h.rows[1][i]...)
	}
	return out, nil
}

func (h *fakeHost) deleteByIndexPoint(index indexID, point []byte) (uint32, error) {
	found := h.findRows(1, index, point)
	kept := h.rows[1][:0:0]
	for i, row := range h.rows[1] {
		if !contains(found, i) {
			kept = append(kept, row)
		}
	}
	h.rows[1] = kept
	return uint32(len(found)), nil
}

// withinBound reports whether id satisfies an encoded Bound<u64>. isLower selects the comparison direction.
func withinBound(id uint64, encoded []byte, isLower bool) bool {
	switch encoded[0] {
	case boundUnbounded:
		return true
	case boundIncluded, boundExcluded:
		v := binary.LittleEndian.Uint64(encoded[1:])
		inclusive := encoded[0] == boundIncluded
		switch {
		case id == v:
			return inclusive
		case isLower:
			return id > v
		default:
			return id < v
		}
	}
	panic("bad bound tag")
}

// rangeRows finds rows by the id index. It supports only an empty prefix.
func (h *fakeHost) rangeRows(index indexID, prefixElems uint16, lower, upper []byte) []int {
	if index != 1 || prefixElems != 0 {
		panic("fake host: ranges are only supported on the id index with an empty prefix")
	}
	var found []int
	for i, row := range h.rows[1] {
		id := binary.LittleEndian.Uint64(row)
		if withinBound(id, lower, true) && withinBound(id, upper, false) {
			found = append(found, i)
		}
	}
	return found
}

func (h *fakeHost) scanIndexRange(index indexID, _ []byte, prefixElems uint16, lower, upper []byte) ([]byte, error) {
	var out []byte
	for _, i := range h.rangeRows(index, prefixElems, lower, upper) {
		out = append(out, h.rows[1][i]...)
	}
	return out, nil
}

func (h *fakeHost) deleteByIndexRange(index indexID, _ []byte, prefixElems uint16, lower, upper []byte) (uint32, error) {
	found := h.rangeRows(index, prefixElems, lower, upper)
	kept := h.rows[1][:0:0]
	for i, row := range h.rows[1] {
		if !contains(found, i) {
			kept = append(kept, row)
		}
	}
	h.rows[1] = kept
	return uint32(len(found)), nil
}

func contains(xs []int, x int) bool {
	for _, v := range xs {
		if v == x {
			return true
		}
	}
	return false
}

func (h *fakeHost) rowCount(table tableID) (uint64, error) { return uint64(len(h.rows[table])), nil }

func (h *fakeHost) readSource(source uint32) ([]byte, error) {
	data, ok := h.sources[source]
	if !ok {
		return nil, ErrNoSuchBytes
	}
	return data, nil
}

func (h *fakeHost) writeSink(sink uint32, data []byte) error {
	h.sinks[sink] = append(h.sinks[sink], data...)
	return nil
}

func (h *fakeHost) startTx() (int64, error) {
	if h.inTx {
		return 0, ErrNoSuchRow // stands in for WOULD_BLOCK_TRANSACTION
	}
	h.inTx = true
	h.txLog = append(h.txLog, "start")
	return 1, nil
}

func (h *fakeHost) commitTx() error {
	h.inTx = false
	h.txLog = append(h.txLog, "commit")
	return nil
}

func (h *fakeHost) abortTx() error {
	h.inTx = false
	h.txLog = append(h.txLog, "abort")
	return nil
}

func (h *fakeHost) moduleIdentity() [32]byte { return h.identity }

func (h *fakeHost) log(_ LogLevel, message string) { h.logs = append(h.logs, message) }
