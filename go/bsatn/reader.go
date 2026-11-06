package bsatn

import (
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"unicode/utf8"
)

// ErrUnexpectedEOF is reported when the input ends before a value is complete.
var ErrUnexpectedEOF = errors.New("bsatn: unexpected end of input")

// ErrTrailingData is reported by ExpectEOF when bytes remain after a value.
var ErrTrailingData = errors.New("bsatn: trailing data after value")

// Reader decodes BSATN values from a byte slice.
//
// Reader records the first failure and turns every later read into a no-op
// that returns the zero value, like bufio.Scanner. Row decoders can then read
// all their fields in a straight line and check Err once at the end.
// Callers must check Err before trusting any decoded value.
type Reader struct {
	data []byte
	pos  int
	err  error
}

// NewReader returns a Reader over data. The Reader does not copy data.
func NewReader(data []byte) *Reader { return &Reader{data: data} }

// Err returns the first error encountered, or nil.
func (r *Reader) Err() error { return r.err }

// Remaining returns the number of unread bytes.
func (r *Reader) Remaining() int { return len(r.data) - r.pos }

// Fail records err if no error has been recorded yet. Custom decoders use it
// to report invalid values, such as an unknown sum tag.
func (r *Reader) Fail(err error) {
	if r.err == nil {
		r.err = err
	}
}

// ExpectEOF fails the reader when unread bytes remain.
func (r *Reader) ExpectEOF() {
	if r.err == nil && r.Remaining() != 0 {
		r.err = fmt.Errorf("%w: %d bytes left", ErrTrailingData, r.Remaining())
	}
}

func (r *Reader) take(n int) []byte {
	if r.err != nil {
		return nil
	}
	if n < 0 || n > r.Remaining() {
		r.err = fmt.Errorf("%w: need %d bytes at offset %d, have %d", ErrUnexpectedEOF, n, r.pos, r.Remaining())
		return nil
	}
	b := r.data[r.pos : r.pos+n]
	r.pos += n
	return b
}

// Bool reads a bool. Any byte other than 0 or 1 is an error.
func (r *Reader) Bool() bool {
	b := r.take(1)
	if b == nil {
		return false
	}
	if b[0] > 1 {
		r.Fail(fmt.Errorf("bsatn: invalid bool byte %d", b[0]))
		return false
	}
	return b[0] == 1
}

// U8 reads a u8.
func (r *Reader) U8() uint8 {
	b := r.take(1)
	if b == nil {
		return 0
	}
	return b[0]
}

// I8 reads an i8.
func (r *Reader) I8() int8 { return int8(r.U8()) }

// U16 reads a little-endian u16.
func (r *Reader) U16() uint16 {
	b := r.take(2)
	if b == nil {
		return 0
	}
	return binary.LittleEndian.Uint16(b)
}

// I16 reads a little-endian i16.
func (r *Reader) I16() int16 { return int16(r.U16()) }

// U32 reads a little-endian u32.
func (r *Reader) U32() uint32 {
	b := r.take(4)
	if b == nil {
		return 0
	}
	return binary.LittleEndian.Uint32(b)
}

// I32 reads a little-endian i32.
func (r *Reader) I32() int32 { return int32(r.U32()) }

// U64 reads a little-endian u64.
func (r *Reader) U64() uint64 {
	b := r.take(8)
	if b == nil {
		return 0
	}
	return binary.LittleEndian.Uint64(b)
}

// I64 reads a little-endian i64.
func (r *Reader) I64() int64 { return int64(r.U64()) }

// U128 reads a little-endian u128.
func (r *Reader) U128() U128 {
	lo := r.U64()
	hi := r.U64()
	return U128{Lo: lo, Hi: hi}
}

// I128 reads a little-endian i128.
func (r *Reader) I128() I128 {
	lo := r.U64()
	hi := r.I64()
	return I128{Lo: lo, Hi: hi}
}

// U256 reads a u256 as 32 little-endian bytes.
func (r *Reader) U256() U256 {
	var v U256
	copy(v[:], r.take(len(v)))
	return v
}

// I256 reads an i256 as 32 little-endian bytes.
func (r *Reader) I256() I256 {
	var v I256
	copy(v[:], r.take(len(v)))
	return v
}

// F32 reads an IEEE 754 binary32 value.
func (r *Reader) F32() float32 { return math.Float32frombits(r.U32()) }

// F64 reads an IEEE 754 binary64 value.
func (r *Reader) F64() float64 { return math.Float64frombits(r.U64()) }

// String reads a length-prefixed string. Invalid UTF-8 is an error.
func (r *Reader) String() string {
	b := r.ByteSlice()
	if b == nil {
		return ""
	}
	if !utf8.Valid(b) {
		r.Fail(errors.New("bsatn: string is not valid UTF-8"))
		return ""
	}
	return string(b)
}

// ByteSlice reads a length-prefixed byte array. The result aliases the input.
func (r *Reader) ByteSlice() []byte {
	n := r.U32()
	if r.err != nil {
		return nil
	}
	b := r.take(int(n))
	if b == nil && r.err == nil {
		return []byte{}
	}
	return b
}

// ArrayLen reads the u32 element count that precedes array elements.
// It rejects counts that cannot fit in the remaining input, which stops
// hostile lengths from forcing huge allocations.
func (r *Reader) ArrayLen() int {
	n := r.U32()
	if r.err != nil {
		return 0
	}
	if int(n) > r.Remaining() {
		r.Fail(fmt.Errorf("%w: array claims %d elements but only %d bytes remain", ErrUnexpectedEOF, n, r.Remaining()))
		return 0
	}
	return int(n)
}

// Tag reads the u8 variant index that starts a sum value.
func (r *Reader) Tag() uint8 { return r.U8() }

// OptionIsSome reads an Option tag and reports whether a payload follows.
// An unknown tag is an error.
func (r *Reader) OptionIsSome() bool {
	switch tag := r.Tag(); tag {
	case OptionSomeTag:
		return r.err == nil
	case OptionNoneTag:
		return false
	default:
		r.Fail(fmt.Errorf("bsatn: invalid option tag %d", tag))
		return false
	}
}

// Raw reads n bytes without a length prefix. The result aliases the input.
func (r *Reader) Raw(n int) []byte { return r.take(n) }

// Identity reads an Identity.
func (r *Reader) Identity() Identity {
	var v Identity
	copy(v[:], r.take(len(v)))
	return v
}

// ConnectionID reads a ConnectionID.
func (r *Reader) ConnectionID() ConnectionID {
	var v ConnectionID
	copy(v[:], r.take(len(v)))
	return v
}

// Timestamp reads a Timestamp.
func (r *Reader) Timestamp() Timestamp { return Timestamp(r.I64()) }

// TimeDuration reads a TimeDuration.
func (r *Reader) TimeDuration() TimeDuration { return TimeDuration(r.I64()) }
