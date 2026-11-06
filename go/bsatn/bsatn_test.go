package bsatn_test

import (
	"bytes"
	"errors"
	"math"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

func TestWriterProducesLittleEndianGoldenBytes(t *testing.T) {
	tests := []struct {
		name  string
		write func(*bsatn.Writer)
		want  []byte
	}{
		{"bool true", func(w *bsatn.Writer) { w.Bool(true) }, []byte{1}},
		{"u16", func(w *bsatn.Writer) { w.U16(0x0102) }, []byte{2, 1}},
		{"u32", func(w *bsatn.Writer) { w.U32(0x01020304) }, []byte{4, 3, 2, 1}},
		{"i32 negative", func(w *bsatn.Writer) { w.I32(-2) }, []byte{0xfe, 0xff, 0xff, 0xff}},
		{"string", func(w *bsatn.Writer) { w.String("hi") }, []byte{2, 0, 0, 0, 'h', 'i'}},
		{"option none", func(w *bsatn.Writer) { w.None() }, []byte{1}},
		{"option some u8", func(w *bsatn.Writer) { w.Some(); w.U8(9) }, []byte{0, 9}},
		{"u128", func(w *bsatn.Writer) { w.U128(bsatn.U128{Lo: 1, Hi: 2}) }, []byte{1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0}},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			w := bsatn.NewWriter(0)
			tc.write(w)
			if !bytes.Equal(w.Bytes(), tc.want) {
				t.Fatalf("got % x, want % x", w.Bytes(), tc.want)
			}
		})
	}
}

func TestRoundTripAllPrimitives(t *testing.T) {
	var id bsatn.Identity
	id[0], id[31] = 0xaa, 0xbb
	conn := bsatn.ConnectionID{1, 2, 3}
	u256 := bsatn.U256{7}

	w := bsatn.NewWriter(64)
	w.Bool(true)
	w.U8(255)
	w.I8(-128)
	w.U16(65535)
	w.I16(-32768)
	w.U32(math.MaxUint32)
	w.I32(math.MinInt32)
	w.U64(math.MaxUint64)
	w.I64(math.MinInt64)
	w.U128(bsatn.U128{Lo: 3, Hi: 4})
	w.I128(bsatn.I128{Lo: 5, Hi: -6})
	w.U256(u256)
	w.F32(1.5)
	w.F64(-2.25)
	w.String("héllo")
	w.ByteSlice([]byte{9, 8, 7})
	w.Identity(id)
	w.ConnectionID(conn)
	w.Timestamp(123)
	w.TimeDuration(-456)

	r := bsatn.NewReader(w.Bytes())
	check := func(name string, ok bool) {
		t.Helper()
		if !ok {
			t.Errorf("%s did not round-trip", name)
		}
	}
	check("bool", r.Bool())
	check("u8", r.U8() == 255)
	check("i8", r.I8() == -128)
	check("u16", r.U16() == 65535)
	check("i16", r.I16() == -32768)
	check("u32", r.U32() == math.MaxUint32)
	check("i32", r.I32() == math.MinInt32)
	check("u64", r.U64() == math.MaxUint64)
	check("i64", r.I64() == math.MinInt64)
	check("u128", r.U128() == bsatn.U128{Lo: 3, Hi: 4})
	check("i128", r.I128() == bsatn.I128{Lo: 5, Hi: -6})
	check("u256", r.U256() == u256)
	check("f32", r.F32() == 1.5)
	check("f64", r.F64() == -2.25)
	check("string", r.String() == "héllo")
	check("bytes", bytes.Equal(r.ByteSlice(), []byte{9, 8, 7}))
	check("identity", r.Identity() == id)
	check("connection id", r.ConnectionID() == conn)
	check("timestamp", r.Timestamp() == 123)
	check("duration", r.TimeDuration() == -456)
	r.ExpectEOF()
	if err := r.Err(); err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
}

func TestReaderReportsTruncatedInput(t *testing.T) {
	r := bsatn.NewReader([]byte{1, 2})
	if got := r.U32(); got != 0 {
		t.Fatalf("U32 on short input = %d, want zero value", got)
	}
	if !errors.Is(r.Err(), bsatn.ErrUnexpectedEOF) {
		t.Fatalf("Err() = %v, want ErrUnexpectedEOF", r.Err())
	}
}

func TestReaderKeepsFirstError(t *testing.T) {
	r := bsatn.NewReader(nil)
	r.U8()
	first := r.Err()
	r.U64()
	r.Fail(errors.New("later"))
	if r.Err() != first {
		t.Fatalf("Err() changed from %v to %v", first, r.Err())
	}
}

func TestReaderRejectsInvalidBool(t *testing.T) {
	r := bsatn.NewReader([]byte{2})
	r.Bool()
	if r.Err() == nil {
		t.Fatal("expected an error for bool byte 2")
	}
}

func TestReaderRejectsInvalidUTF8(t *testing.T) {
	r := bsatn.NewReader([]byte{1, 0, 0, 0, 0xff})
	_ = r.String()
	if r.Err() == nil {
		t.Fatal("expected an error for invalid UTF-8")
	}
}

func TestReaderRejectsHostileArrayLength(t *testing.T) {
	r := bsatn.NewReader([]byte{0xff, 0xff, 0xff, 0xff})
	if n := r.ArrayLen(); n != 0 {
		t.Fatalf("ArrayLen = %d, want 0", n)
	}
	if !errors.Is(r.Err(), bsatn.ErrUnexpectedEOF) {
		t.Fatalf("Err() = %v, want ErrUnexpectedEOF", r.Err())
	}
}

func TestReaderRejectsInvalidOptionTag(t *testing.T) {
	r := bsatn.NewReader([]byte{2})
	if r.OptionIsSome() {
		t.Fatal("OptionIsSome = true for tag 2")
	}
	if r.Err() == nil {
		t.Fatal("expected an error for option tag 2")
	}
}

func TestOptionDecoding(t *testing.T) {
	r := bsatn.NewReader([]byte{0, 7, 1})
	if !r.OptionIsSome() || r.U8() != 7 {
		t.Fatal("first option should be Some(7)")
	}
	if r.OptionIsSome() {
		t.Fatal("second option should be None")
	}
	r.ExpectEOF()
	if err := r.Err(); err != nil {
		t.Fatal(err)
	}
}

func TestExpectEOFFlagsTrailingBytes(t *testing.T) {
	r := bsatn.NewReader([]byte{1, 2})
	r.U8()
	r.ExpectEOF()
	if !errors.Is(r.Err(), bsatn.ErrTrailingData) {
		t.Fatalf("Err() = %v, want ErrTrailingData", r.Err())
	}
}

func TestIdentityHexIsBigEndian(t *testing.T) {
	var id bsatn.Identity
	id[0] = 0x01 // least significant byte on the wire
	hex := id.Hex()
	if want := "0000000000000000000000000000000000000000000000000000000000000001"; hex != want {
		t.Fatalf("Hex() = %s, want %s", hex, want)
	}
	back, err := bsatn.ParseIdentity(hex)
	if err != nil || back != id {
		t.Fatalf("ParseIdentity(%s) = %v, %v", hex, back, err)
	}
}

func TestParseIdentityRejectsBadInput(t *testing.T) {
	for _, in := range []string{"", "abc", "zz" + string(make([]byte, 62))} {
		if _, err := bsatn.ParseIdentity(in); err == nil {
			t.Errorf("ParseIdentity(%q) succeeded, want error", in)
		}
	}
}

func TestConnectionIDZero(t *testing.T) {
	if !(bsatn.ConnectionID{}).IsZero() {
		t.Fatal("zero value should report IsZero")
	}
	if (bsatn.ConnectionID{1}).IsZero() {
		t.Fatal("non-zero value should not report IsZero")
	}
}

func TestTimeConversions(t *testing.T) {
	now := time.Date(2026, 11, 6, 12, 0, 0, 123_000, time.UTC)
	if got := bsatn.TimestampFromTime(now).Time(); !got.Equal(now) {
		t.Fatalf("timestamp round trip = %v, want %v", got, now)
	}
	d := 1500 * time.Millisecond
	if got := bsatn.TimeDurationFromDuration(d).Duration(); got != d {
		t.Fatalf("duration round trip = %v, want %v", got, d)
	}
}

func TestScheduleAtRoundTripAndGoldenBytes(t *testing.T) {
	w := bsatn.NewWriter(32)
	w.ScheduleAt(bsatn.ScheduleAt{Interval: 5})
	w.ScheduleAt(bsatn.ScheduleAt{IsTime: true, Time: 7})
	want := []byte{0, 5, 0, 0, 0, 0, 0, 0, 0, 1, 7, 0, 0, 0, 0, 0, 0, 0}
	if !bytes.Equal(w.Bytes(), want) {
		t.Fatalf("got % x, want % x", w.Bytes(), want)
	}

	r := bsatn.NewReader(w.Bytes())
	if got := r.ScheduleAt(); got.IsTime || got.Interval != 5 {
		t.Fatalf("interval variant = %+v", got)
	}
	if got := r.ScheduleAt(); !got.IsTime || got.Time != 7 {
		t.Fatalf("time variant = %+v", got)
	}
	r.ExpectEOF()
	if err := r.Err(); err != nil {
		t.Fatal(err)
	}
}

func TestScheduleAtRejectsUnknownTag(t *testing.T) {
	r := bsatn.NewReader([]byte{9})
	r.ScheduleAt()
	if r.Err() == nil {
		t.Fatal("expected an error for schedule_at tag 9")
	}
}

type inner struct{ A uint16 }

type sample struct {
	ID      uint64 `stdb:"primary_key"`
	Name    string
	Tags    []string
	Maybe   *int32
	Missing *string
	In      inner
	Raw     []byte
	Who     bsatn.Identity
	At      bsatn.Timestamp
	When    bsatn.ScheduleAt
	Skipped string `stdb:"-"`
	hidden  int
}

func TestMarshalRoundTripsStructs(t *testing.T) {
	seven := int32(-7)
	in := sample{
		ID: 9, Name: "n", Tags: []string{"a", "b"}, Maybe: &seven, In: inner{3},
		Raw: []byte{1, 2}, Who: bsatn.Identity{5}, At: 42,
		When: bsatn.ScheduleAt{IsTime: true, Time: 8}, Skipped: "ignored", hidden: 1,
	}
	data, err := bsatn.Marshal(in)
	if err != nil {
		t.Fatal(err)
	}
	out, err := bsatn.Unmarshal[sample](data)
	if err != nil {
		t.Fatal(err)
	}
	if out.ID != 9 || out.Name != "n" || len(out.Tags) != 2 || out.Tags[1] != "b" || out.Maybe == nil || *out.Maybe != -7 ||
		out.Missing != nil || out.In.A != 3 || !bytes.Equal(out.Raw, []byte{1, 2}) || out.Who[0] != 5 || out.At != 42 ||
		!out.When.IsTime || out.When.Time != 8 {
		t.Fatalf("round trip lost data: %+v", out)
	}
	if out.Skipped != "" || out.hidden != 0 {
		t.Fatalf("skipped fields must not travel: %+v", out)
	}
}

func TestMarshalGoldenBytes(t *testing.T) {
	type row struct {
		ID   uint16
		Name string
		Opt  *uint8
	}
	got, err := bsatn.Marshal(row{ID: 0x0102, Name: "x"})
	if err != nil {
		t.Fatal(err)
	}
	want := []byte{2, 1, 1, 0, 0, 0, 'x', 1} // u16, string, option none
	if !bytes.Equal(got, want) {
		t.Fatalf("got % x, want % x", got, want)
	}
}

func TestUnmarshalRejectsBadInput(t *testing.T) {
	if _, err := bsatn.Unmarshal[inner]([]byte{1}); !errors.Is(err, bsatn.ErrUnexpectedEOF) {
		t.Fatalf("truncated: %v", err)
	}
	if _, err := bsatn.Unmarshal[inner]([]byte{1, 0, 9}); !errors.Is(err, bsatn.ErrTrailingData) {
		t.Fatalf("trailing: %v", err)
	}
}

func TestCheckTypeRejectsUnsupportedTypes(t *testing.T) {
	type withInt struct{ N int }
	type withMap struct{ M map[string]int }
	type withArray struct{ A [3]uint32 }
	for name, fn := range map[string]func() error{
		"int":   func() error { _, err := bsatn.Marshal(withInt{}); return err },
		"map":   func() error { _, err := bsatn.Marshal(withMap{}); return err },
		"array": func() error { _, err := bsatn.Marshal(withArray{}); return err },
	} {
		if err := fn(); err == nil {
			t.Errorf("%s: expected an error", name)
		}
	}
}

func TestStructFieldsNamesAndOptions(t *testing.T) {
	type row struct {
		UserID     uint64 `stdb:"primary_key,auto_inc"`
		Display    string `stdb:"name=shown,unique"`
		HTTPServer string
	}
	fields := bsatn.StructFields(reflect.TypeFor[row]())
	names := []string{fields[0].Name, fields[1].Name, fields[2].Name}
	if strings.Join(names, ",") != "user_id,shown,http_server" {
		t.Fatalf("names = %v", names)
	}
	if !fields[0].Has("primary_key") || !fields[0].Has("auto_inc") || !fields[1].Has("unique") || fields[1].Has("name=shown") {
		t.Fatalf("options wrong: %+v", fields)
	}
}

func TestSnakeCase(t *testing.T) {
	for in, want := range map[string]string{
		"ID": "id", "Name": "name", "JoinedAt": "joined_at", "UserID": "user_id", "HTTPServer": "http_server",
		"A1B": "a1_b", "x": "x",
	} {
		if got := bsatn.SnakeCase(in); got != want {
			t.Errorf("SnakeCase(%q) = %q, want %q", in, got, want)
		}
	}
}
