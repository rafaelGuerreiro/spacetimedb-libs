package bsatn_test

import (
	"bytes"
	"reflect"
	"strings"
	"testing"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

type color uint8

const (
	red color = iota
	green
	blue
)

type shape interface{ isShape() }

type circle struct{ Radius float32 }
type rect struct{ W, H uint16 }
type empty struct{}

func (circle) isShape() {}
func (rect) isShape()   {}
func (empty) isShape()  {}

type stranger struct{}

func (stranger) isShape() {}

type drawing struct {
	Fill  color
	Outer shape
	Inner *shape
	Parts []shape
}

var _ = bsatn.RegisterEnum[color]("Red", "Green", "Blue")
var _ = bsatn.RegisterSum[shape](
	bsatn.Variant[circle]("Circle"),
	bsatn.Variant[rect]("Rect"),
	bsatn.Variant[empty]("Empty"),
)

func TestEnumGoldenBytesAndRoundTrip(t *testing.T) {
	data, err := bsatn.Marshal(blue)
	if err != nil || !bytes.Equal(data, []byte{2}) {
		t.Fatalf("Marshal(blue) = % x, %v; want 02", data, err)
	}
	got, err := bsatn.Unmarshal[color](data)
	if err != nil || got != blue {
		t.Fatalf("Unmarshal = %v, %v", got, err)
	}
}

func TestSumGoldenBytes(t *testing.T) {
	data, err := bsatn.Marshal[shape](rect{W: 1, H: 2})
	if err != nil {
		t.Fatal(err)
	}
	want := []byte{1, 1, 0, 2, 0} // tag 1, then u16 W, u16 H
	if !bytes.Equal(data, want) {
		t.Fatalf("got % x, want % x", data, want)
	}
}

func TestSumsInsideStructsRoundTrip(t *testing.T) {
	var inner shape = empty{}
	in := drawing{Fill: green, Outer: circle{Radius: 1.5}, Inner: &inner, Parts: []shape{rect{3, 4}, circle{2}}}
	data, err := bsatn.Marshal(in)
	if err != nil {
		t.Fatal(err)
	}
	out, err := bsatn.Unmarshal[drawing](data)
	if err != nil {
		t.Fatal(err)
	}
	if out.Fill != green || out.Outer != (circle{1.5}) || out.Inner == nil || *out.Inner != (empty{}) ||
		len(out.Parts) != 2 || out.Parts[0] != (rect{3, 4}) || out.Parts[1] != (circle{2}) {
		t.Fatalf("round trip = %+v", out)
	}
}

func TestSumErrors(t *testing.T) {
	if _, err := bsatn.Marshal[color](color(7)); err == nil {
		t.Error("an out-of-range enum value should fail")
	}
	if _, err := bsatn.Marshal[shape](nil); err == nil {
		t.Error("a nil sum value should fail")
	}
	if _, err := bsatn.Marshal[shape](stranger{}); err == nil {
		t.Error("an unregistered variant should fail")
	}
	if _, err := bsatn.Unmarshal[shape]([]byte{9}); err == nil {
		t.Error("an unknown tag should fail")
	}
	if _, err := bsatn.Unmarshal[color]([]byte{3}); err == nil {
		t.Error("an unknown enum tag should fail")
	}
	if _, err := bsatn.Unmarshal[shape]([]byte{0, 1}); err == nil {
		t.Error("a truncated payload should fail")
	}
}

func TestLookupSum(t *testing.T) {
	info, ok := bsatn.LookupSum(reflect.TypeFor[color]())
	if !ok || !info.IsEnum || len(info.Variants) != 3 || info.Variants[1].Name != "Green" {
		t.Fatalf("enum info = %+v, %v", info, ok)
	}
	info, ok = bsatn.LookupSum(reflect.TypeFor[shape]())
	if !ok || info.IsEnum || info.Variants[0].Type != reflect.TypeFor[circle]() {
		t.Fatalf("sum info = %+v, %v", info, ok)
	}
	if _, ok := bsatn.LookupSum(reflect.TypeFor[string]()); ok {
		t.Fatal("string is not a sum")
	}
}

func TestRegistrationPanics(t *testing.T) {
	type unregistered interface{ nope() }
	type onlyOnce uint8
	type iface interface{ m() }
	tests := map[string]func(){
		"enum on string":     func() { bsatn.RegisterEnum[string]("a") },
		"enum without names": func() { bsatn.RegisterEnum[onlyOnce]() },
		"duplicate names":    func() { bsatn.RegisterEnum[onlyOnce]("a", "a") },
		"sum on a struct":    func() { bsatn.RegisterSum[circle](bsatn.Variant[circle]("c")) },
		"variant not impl":   func() { bsatn.RegisterSum[unregistered](bsatn.Variant[circle]("c")) },
		"registered twice":   func() { bsatn.RegisterEnum[color]("a") },
		"no variants":        func() { bsatn.RegisterSum[iface]() },
		"pointer variant":    func() { bsatn.RegisterSum[shape](bsatn.Variant[*circle]("c")) },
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

func TestCheckTypeRejectsUnregisteredInterfacesAndRecursion(t *testing.T) {
	type anyIface interface{ x() }
	type node struct{ Next *node }
	type holder struct{ V anyIface }
	if err := bsatn.CheckType(reflect.TypeFor[holder]()); err == nil || !strings.Contains(err.Error(), "RegisterSum") {
		t.Fatalf("unregistered interface: %v", err)
	}
	if err := bsatn.CheckType(reflect.TypeFor[node]()); err == nil || !strings.Contains(err.Error(), "recursive") {
		t.Fatalf("recursive struct: %v", err)
	}
}
