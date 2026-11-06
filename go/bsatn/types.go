package bsatn

import (
	"encoding/hex"
	"fmt"
	"time"
)

// U128 is an unsigned 128-bit integer stored as two little-endian halves.
type U128 struct{ Lo, Hi uint64 }

// I128 is a signed 128-bit integer; Hi carries the sign.
type I128 struct {
	Lo uint64
	Hi int64
}

// U256 is an unsigned 256-bit integer as 32 little-endian bytes.
type U256 [32]byte

// I256 is a signed 256-bit integer as 32 little-endian two's complement bytes.
type I256 [32]byte

// Identity uniquely identifies a user or module. On the wire it is a u256,
// so the array holds the little-endian bytes. Its hex form is big-endian.
type Identity [32]byte

// ConnectionID identifies one client connection. On the wire it is a u128,
// so the array holds the little-endian bytes. Its hex form is big-endian.
type ConnectionID [16]byte

// IsZero reports whether the ID is the all-zero value, which the host uses for "no connection".
func (c ConnectionID) IsZero() bool { return c == ConnectionID{} }

// Hex returns the big-endian hexadecimal form used by SpacetimeDB tooling.
func (i Identity) Hex() string { return hexBigEndian(i[:]) }

// String implements fmt.Stringer.
func (i Identity) String() string { return i.Hex() }

// Hex returns the big-endian hexadecimal form used by SpacetimeDB tooling.
func (c ConnectionID) Hex() string { return hexBigEndian(c[:]) }

// String implements fmt.Stringer.
func (c ConnectionID) String() string { return c.Hex() }

// ParseIdentity parses the big-endian hex form produced by Identity.Hex.
func ParseIdentity(s string) (Identity, error) {
	var id Identity
	if err := parseHexBigEndian(id[:], s); err != nil {
		return Identity{}, fmt.Errorf("bsatn: parse identity %q: %w", s, err)
	}
	return id, nil
}

// ParseConnectionID parses the big-endian hex form produced by ConnectionID.Hex.
func ParseConnectionID(s string) (ConnectionID, error) {
	var id ConnectionID
	if err := parseHexBigEndian(id[:], s); err != nil {
		return ConnectionID{}, fmt.Errorf("bsatn: parse connection id %q: %w", s, err)
	}
	return id, nil
}

func hexBigEndian(le []byte) string {
	be := make([]byte, len(le))
	for i, b := range le {
		be[len(le)-1-i] = b
	}
	return hex.EncodeToString(be)
}

func parseHexBigEndian(dst []byte, s string) error {
	if len(s) != 2*len(dst) {
		return fmt.Errorf("want %d hex characters, got %d", 2*len(dst), len(s))
	}
	be, err := hex.DecodeString(s)
	if err != nil {
		return err
	}
	for i, b := range be {
		dst[len(dst)-1-i] = b
	}
	return nil
}

// Timestamp is a point in time as microseconds since the Unix epoch.
type Timestamp int64

// TimestampFromTime converts t, truncating to microsecond precision.
func TimestampFromTime(t time.Time) Timestamp { return Timestamp(t.UnixMicro()) }

// Time converts the timestamp to a time.Time in UTC.
func (t Timestamp) Time() time.Time { return time.UnixMicro(int64(t)).UTC() }

// TimeDuration is a signed span of time in microseconds.
type TimeDuration int64

// TimeDurationFromDuration converts d, truncating to microsecond precision.
func TimeDurationFromDuration(d time.Duration) TimeDuration { return TimeDuration(d.Microseconds()) }

// Duration converts the span to a time.Duration.
func (d TimeDuration) Duration() time.Duration { return time.Duration(d) * time.Microsecond }

// Identity writes an Identity as a little-endian u256.
func (w *Writer) Identity(v Identity) { w.buf = append(w.buf, v[:]...) }

// ConnectionID writes a ConnectionID as a little-endian u128.
func (w *Writer) ConnectionID(v ConnectionID) { w.buf = append(w.buf, v[:]...) }

// Timestamp writes a Timestamp as an i64 of microseconds.
func (w *Writer) Timestamp(v Timestamp) { w.I64(int64(v)) }

// TimeDuration writes a TimeDuration as an i64 of microseconds.
func (w *Writer) TimeDuration(v TimeDuration) { w.I64(int64(v)) }

// ScheduleAt says when a scheduled reducer runs: repeatedly every Interval,
// or once at an absolute Time.
type ScheduleAt struct {
	// IsTime selects the Time variant. When false, Interval applies.
	IsTime   bool
	Interval TimeDuration
	Time     Timestamp
}

const (
	scheduleAtIntervalTag uint8 = 0
	scheduleAtTimeTag     uint8 = 1
)

// ScheduleAt writes a ScheduleAt sum value.
func (w *Writer) ScheduleAt(v ScheduleAt) {
	if v.IsTime {
		w.Tag(scheduleAtTimeTag)
		w.Timestamp(v.Time)
		return
	}
	w.Tag(scheduleAtIntervalTag)
	w.TimeDuration(v.Interval)
}

// ScheduleAt reads a ScheduleAt sum value. An unknown tag is an error.
func (r *Reader) ScheduleAt() ScheduleAt {
	switch tag := r.Tag(); tag {
	case scheduleAtIntervalTag:
		return ScheduleAt{Interval: r.TimeDuration()}
	case scheduleAtTimeTag:
		return ScheduleAt{IsTime: true, Time: r.Timestamp()}
	default:
		r.Fail(fmt.Errorf("bsatn: invalid schedule_at tag %d", tag))
		return ScheduleAt{}
	}
}
