//go:build tinygo

package bindings

import (
	"unsafe"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// Host imports. The module name encodes the ABI version, see spacetimedb-bindings-sys.
// Every function returns 0 or an errno unless noted.

//go:wasmimport spacetime_10.0 table_id_from_name
func rawTableIDFromName(name *byte, nameLen uint32, out *uint32) uint32

//go:wasmimport spacetime_10.0 index_id_from_name
func rawIndexIDFromName(name *byte, nameLen uint32, out *uint32) uint32

//go:wasmimport spacetime_10.0 datastore_table_row_count
func rawRowCount(table uint32, out *uint64) uint32

//go:wasmimport spacetime_10.0 datastore_table_scan_bsatn
func rawTableScan(table uint32, out *uint32) uint32

//go:wasmimport spacetime_10.0 datastore_insert_bsatn
func rawInsert(table uint32, row *byte, rowLen *uint32) uint32

//go:wasmimport spacetime_10.0 datastore_update_bsatn
func rawUpdate(table, index uint32, row *byte, rowLen *uint32) uint32

//go:wasmimport spacetime_10.0 row_iter_bsatn_advance
func rawRowIterAdvance(iter uint32, buf *byte, bufLen *uint32) int32

//go:wasmimport spacetime_10.0 row_iter_bsatn_close
func rawRowIterClose(iter uint32) uint32

//go:wasmimport spacetime_10.0 bytes_source_read
func rawBytesSourceRead(source uint32, buf *byte, bufLen *uint32) int32

//go:wasmimport spacetime_10.0 bytes_sink_write
func rawBytesSinkWrite(sink uint32, buf *byte, bufLen *uint32) uint32

//go:wasmimport spacetime_10.0 identity
func rawIdentity(out *byte)

//go:wasmimport spacetime_10.0 console_log
func rawConsoleLog(level uint32, target *byte, targetLen uint32, file *byte, fileLen uint32, line uint32, msg *byte, msgLen uint32)

//go:wasmimport spacetime_10.0 datastore_index_scan_range_bsatn
func rawIndexScanRange(index uint32, prefix *byte, prefixLen, prefixElems uint32, lower *byte, lowerLen uint32, upper *byte, upperLen uint32, out *uint32) uint32

//go:wasmimport spacetime_10.0 datastore_delete_by_index_scan_range_bsatn
func rawDeleteByIndexRange(index uint32, prefix *byte, prefixLen, prefixElems uint32, lower *byte, lowerLen uint32, upper *byte, upperLen uint32, out *uint32) uint32

//go:wasmimport spacetime_10.3 procedure_start_mut_tx
func rawStartTx(out *int64) uint32

//go:wasmimport spacetime_10.3 procedure_commit_mut_tx
func rawCommitTx() uint32

//go:wasmimport spacetime_10.3 procedure_abort_mut_tx
func rawAbortTx() uint32

//go:wasmimport spacetime_10.4 datastore_index_scan_point_bsatn
func rawIndexScanPoint(index uint32, point *byte, pointLen uint32, out *uint32) uint32

//go:wasmimport spacetime_10.4 datastore_delete_by_index_scan_point_bsatn
func rawDeleteByIndexPoint(index uint32, point *byte, pointLen uint32, out *uint32) uint32

func init() { sys = wasmHost{} }

// The host's "usize" and pointers are 32-bit on wasm32, so lengths are uint32.
// Exporting from this package (not main) keeps modules free of boilerplate.

//go:wasmexport __describe_module__
func exportDescribeModule(sink uint32) { describe(sink) }

//go:wasmexport __call_reducer__
func exportCallReducer(id uint32, s0, s1, s2, s3, c0, c1, timestamp uint64, args, errSink uint32) int32 {
	return callReducer(id, [4]uint64{s0, s1, s2, s3}, c0, c1, timestamp, args, errSink)
}

//go:wasmexport __call_procedure__
func exportCallProcedure(id uint32, s0, s1, s2, s3, c0, c1, timestamp uint64, args, resultSink uint32) int32 {
	return callProcedure(id, [4]uint64{s0, s1, s2, s3}, c0, c1, timestamp, args, resultSink)
}

//go:wasmexport __call_view__
func exportCallView(id uint32, s0, s1, s2, s3 uint64, args, sink uint32) int32 {
	return callView(registry.views, id, senderIdentity([4]uint64{s0, s1, s2, s3}), args, sink)
}

//go:wasmexport __call_view_anon__
func exportCallViewAnon(id uint32, args, sink uint32) int32 {
	return callView(registry.anonViews, id, bsatn.Identity{}, args, sink)
}

type wasmHost struct{}

// first returns a pointer to b's first byte, or nil for an empty slice.
func first(b []byte) *byte { return unsafe.SliceData(b) }

func errnoOf(code uint32) error {
	if code == 0 {
		return nil
	}
	return Errno(code)
}

func (wasmHost) tableIDFromName(name string) (tableID, error) {
	var out uint32
	b := []byte(name)
	if err := errnoOf(rawTableIDFromName(first(b), uint32(len(b)), &out)); err != nil {
		return 0, err
	}
	return tableID(out), nil
}

func (wasmHost) indexIDFromName(name string) (indexID, error) {
	var out uint32
	b := []byte(name)
	if err := errnoOf(rawIndexIDFromName(first(b), uint32(len(b)), &out)); err != nil {
		return 0, err
	}
	return indexID(out), nil
}

func (wasmHost) rowCount(table tableID) (uint64, error) {
	var out uint64
	if err := errnoOf(rawRowCount(uint32(table), &out)); err != nil {
		return 0, err
	}
	return out, nil
}

// writeBack passes row to a call that rewrites it in place, such as insert with auto-increment.
func writeBack(row []byte, call func(ptr *byte, n *uint32) uint32) ([]byte, error) {
	buf := make([]byte, len(row))
	copy(buf, row)
	n := uint32(len(buf))
	if err := errnoOf(call(first(buf), &n)); err != nil {
		return nil, err
	}
	return buf[:n], nil
}

func (wasmHost) insert(table tableID, row []byte) ([]byte, error) {
	return writeBack(row, func(ptr *byte, n *uint32) uint32 { return rawInsert(uint32(table), ptr, n) })
}

func (wasmHost) update(table tableID, index indexID, row []byte) ([]byte, error) {
	return writeBack(row, func(ptr *byte, n *uint32) uint32 { return rawUpdate(uint32(table), uint32(index), ptr, n) })
}

func (wasmHost) scanTable(table tableID) ([]byte, error) {
	var iter uint32
	if err := errnoOf(rawTableScan(uint32(table), &iter)); err != nil {
		return nil, err
	}
	return drainRowIter(iter)
}

func (wasmHost) scanIndexPoint(index indexID, point []byte) ([]byte, error) {
	var iter uint32
	if err := errnoOf(rawIndexScanPoint(uint32(index), first(point), uint32(len(point)), &iter)); err != nil {
		return nil, err
	}
	return drainRowIter(iter)
}

func (wasmHost) deleteByIndexPoint(index indexID, point []byte) (uint32, error) {
	var deleted uint32
	if err := errnoOf(rawDeleteByIndexPoint(uint32(index), first(point), uint32(len(point)), &deleted)); err != nil {
		return 0, err
	}
	return deleted, nil
}

func (wasmHost) scanIndexRange(index indexID, prefix []byte, prefixElems uint16, lower, upper []byte) ([]byte, error) {
	var iter uint32
	err := errnoOf(rawIndexScanRange(uint32(index), first(prefix), uint32(len(prefix)), uint32(prefixElems),
		first(lower), uint32(len(lower)), first(upper), uint32(len(upper)), &iter))
	if err != nil {
		return nil, err
	}
	return drainRowIter(iter)
}

func (wasmHost) deleteByIndexRange(index indexID, prefix []byte, prefixElems uint16, lower, upper []byte) (uint32, error) {
	var deleted uint32
	err := errnoOf(rawDeleteByIndexRange(uint32(index), first(prefix), uint32(len(prefix)), uint32(prefixElems),
		first(lower), uint32(len(lower)), first(upper), uint32(len(upper)), &deleted))
	if err != nil {
		return 0, err
	}
	return deleted, nil
}

const (
	statusExhausted = -1
	statusOK        = 0
)

// drain repeatedly calls a host read function until the host reports exhaustion.
// The host destroys an exhausted iterator or source itself.
// On the first error, abort is called so the caller can release host resources.
func drain(read func(buf *byte, n *uint32) int32, abort func()) ([]byte, error) {
	out := make([]byte, 0, 256)
	for {
		if cap(out) == len(out) {
			out = growTo(out, 2*cap(out)+256)
		}
		spare := out[len(out):cap(out)]
		n := uint32(len(spare))
		status := read(first(spare), &n)
		switch status {
		case statusExhausted:
			return out[:len(out)+int(n)], nil
		case statusOK:
			out = out[:len(out)+int(n)]
		case int32(ErrBufferTooSmall):
			// n now holds the size of the next item.
			out = growTo(out, len(out)+int(n))
		default:
			abort()
			return nil, Errno(status)
		}
	}
}

func growTo(b []byte, capacity int) []byte {
	next := make([]byte, len(b), capacity)
	copy(next, b)
	return next
}

func drainRowIter(iter uint32) ([]byte, error) {
	return drain(
		func(buf *byte, n *uint32) int32 { return rawRowIterAdvance(iter, buf, n) },
		func() { rawRowIterClose(iter) },
	)
}

func (wasmHost) readSource(source uint32) ([]byte, error) {
	return drain(func(buf *byte, n *uint32) int32 { return rawBytesSourceRead(source, buf, n) }, func() {})
}

func (wasmHost) writeSink(sink uint32, data []byte) error {
	for len(data) > 0 {
		n := uint32(len(data))
		if err := errnoOf(rawBytesSinkWrite(sink, first(data), &n)); err != nil {
			return err
		}
		data = data[n:]
	}
	return nil
}

func (wasmHost) startTx() (int64, error) {
	var ts int64
	if err := errnoOf(rawStartTx(&ts)); err != nil {
		return 0, err
	}
	return ts, nil
}

func (wasmHost) commitTx() error { return errnoOf(rawCommitTx()) }
func (wasmHost) abortTx() error  { return errnoOf(rawAbortTx()) }

func (wasmHost) moduleIdentity() [32]byte {
	var id [32]byte
	rawIdentity(&id[0])
	return id
}

func (wasmHost) log(level LogLevel, message string) {
	b := []byte(message)
	rawConsoleLog(uint32(level), nil, 0, nil, 0, 0, first(b), uint32(len(b)))
}
