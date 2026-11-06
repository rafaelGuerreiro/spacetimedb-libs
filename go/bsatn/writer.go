// Package bsatn implements SpacetimeDB's BSATN binary encoding.
//
// BSATN is a compact, non-self-describing format: integers are little-endian,
// strings and arrays are prefixed with a u32 length, sum types are a u8 tag
// followed by the variant payload, and product types are their fields in order.
//
// The package is pure Go and avoids reflection so it also works under TinyGo,
// which is what SpacetimeDB modules are compiled with.
package bsatn

import (
	"encoding/binary"
	"math"
)

// Writer appends BSATN-encoded values to an in-memory buffer.
// Writing never fails, so no method returns an error.
type Writer struct {
	buf []byte
}

// NewWriter returns a Writer with capacity for sizeHint bytes.
func NewWriter(sizeHint int) *Writer {
	return &Writer{buf: make([]byte, 0, sizeHint)}
}

// Bytes returns the encoded bytes. The slice aliases the Writer's buffer.
func (w *Writer) Bytes() []byte { return w.buf }

// Len returns the number of bytes written so far.
func (w *Writer) Len() int { return len(w.buf) }

// Reset empties the Writer while keeping its capacity.
func (w *Writer) Reset() { w.buf = w.buf[:0] }

// Bool writes a bool as a single byte (0 or 1).
func (w *Writer) Bool(v bool) {
	if v {
		w.buf = append(w.buf, 1)
		return
	}
	w.buf = append(w.buf, 0)
}

// U8 writes a u8.
func (w *Writer) U8(v uint8) { w.buf = append(w.buf, v) }

// I8 writes an i8.
func (w *Writer) I8(v int8) { w.buf = append(w.buf, byte(v)) }

// U16 writes a little-endian u16.
func (w *Writer) U16(v uint16) { w.buf = binary.LittleEndian.AppendUint16(w.buf, v) }

// I16 writes a little-endian i16.
func (w *Writer) I16(v int16) { w.U16(uint16(v)) }

// U32 writes a little-endian u32.
func (w *Writer) U32(v uint32) { w.buf = binary.LittleEndian.AppendUint32(w.buf, v) }

// I32 writes a little-endian i32.
func (w *Writer) I32(v int32) { w.U32(uint32(v)) }

// U64 writes a little-endian u64.
func (w *Writer) U64(v uint64) { w.buf = binary.LittleEndian.AppendUint64(w.buf, v) }

// I64 writes a little-endian i64.
func (w *Writer) I64(v int64) { w.U64(uint64(v)) }

// U128 writes a little-endian u128.
func (w *Writer) U128(v U128) {
	w.U64(v.Lo)
	w.U64(v.Hi)
}

// I128 writes a little-endian i128 using two's complement.
func (w *Writer) I128(v I128) {
	w.U64(v.Lo)
	w.U64(uint64(v.Hi))
}

// U256 writes a u256 given as 32 little-endian bytes.
func (w *Writer) U256(v U256) { w.buf = append(w.buf, v[:]...) }

// I256 writes an i256 given as 32 little-endian two's complement bytes.
func (w *Writer) I256(v I256) { w.buf = append(w.buf, v[:]...) }

// F32 writes an IEEE 754 binary32 value.
func (w *Writer) F32(v float32) { w.U32(math.Float32bits(v)) }

// F64 writes an IEEE 754 binary64 value.
func (w *Writer) F64(v float64) { w.U64(math.Float64bits(v)) }

// String writes a u32 byte length followed by the UTF-8 bytes of s.
func (w *Writer) String(s string) {
	w.U32(uint32(len(s)))
	w.buf = append(w.buf, s...)
}

// ByteSlice writes a u32 length followed by raw bytes (a SATS array of u8).
func (w *Writer) ByteSlice(b []byte) {
	w.U32(uint32(len(b)))
	w.buf = append(w.buf, b...)
}

// Raw appends already-encoded bytes without a length prefix.
func (w *Writer) Raw(b []byte) { w.buf = append(w.buf, b...) }

// ArrayLen writes the u32 element count that precedes array elements.
func (w *Writer) ArrayLen(n int) { w.U32(uint32(n)) }

// Tag writes the u8 variant index that starts a sum value.
func (w *Writer) Tag(tag uint8) { w.U8(tag) }

// Some writes the tag of an Option's Some variant. Write the payload next.
func (w *Writer) Some() { w.Tag(OptionSomeTag) }

// None writes an Option's None variant, which has an empty payload.
func (w *Writer) None() { w.Tag(OptionNoneTag) }

// Option tags follow the SATS convention that `some` is declared before `none`.
const (
	OptionSomeTag uint8 = 0
	OptionNoneTag uint8 = 1
)
