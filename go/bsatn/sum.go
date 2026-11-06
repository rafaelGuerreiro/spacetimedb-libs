package bsatn

import (
	"fmt"
	"reflect"
	"sync"
)

// SATS sum types (tagged unions) have no direct Go equivalent, so they are declared
// once, before use, and then work like any other field type.
//
// An enum whose variants carry no data is an integer type:
//
//	type Color uint8
//	const (Red Color = iota; Green; Blue)
//	var _ = bsatn.RegisterEnum[Color]("Red", "Green", "Blue")
//
// A sum whose variants carry data is an interface with one struct type per variant:
//
//	type Shape interface{ isShape() }
//	type Circle struct{ Radius float32 }
//	type Rect struct{ W, H float32 }
//	func (Circle) isShape() {}
//	func (Rect) isShape()   {}
//	var _ = bsatn.RegisterSum[Shape](bsatn.Variant[Circle]("Circle"), bsatn.Variant[Rect]("Rect"))
//
// A variant's tag is its position in the registration, so keep that order stable.
// Register before declaring tables or reducers that use the type: package-level
// variables initialize in source order within a file.

// maxVariants is the most variants a sum can have, as the tag is one byte.
const maxVariants = 256

// SumVariant is one variant of a registered sum or enum.
type SumVariant struct {
	Name string
	// Type is the variant's payload type. It is nil for enum variants.
	Type reflect.Type
}

// SumInfo describes a registered sum or enum type.
type SumInfo struct {
	// IsEnum is true for integer enums, whose variants carry no data.
	IsEnum   bool
	Variants []SumVariant
}

var sums sync.Map // reflect.Type -> SumInfo

// LookupSum returns the registration for t, if it has one.
func LookupSum(t reflect.Type) (SumInfo, bool) {
	v, ok := sums.Load(t)
	if !ok {
		return SumInfo{}, false
	}
	return v.(SumInfo), true
}

// VariantDef names one variant for RegisterSum.
type VariantDef struct {
	name string
	typ  reflect.Type
}

// Variant declares that Go type T is the variant called name.
func Variant[T any](name string) VariantDef {
	return VariantDef{name: name, typ: reflect.TypeFor[T]()}
}

// RegisterEnum declares integer type E as an enum with the given variant names.
// The value 0 is the first name. It panics on misuse, since that is a programming
// error. It returns true so it can initialize a package-level variable.
func RegisterEnum[E any](names ...string) bool {
	t := reflect.TypeFor[E]()
	switch t.Kind() {
	case reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64,
		reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
	default:
		panic(fmt.Sprintf("bsatn: enum %s must have a sized integer underlying type", t))
	}
	info := SumInfo{IsEnum: true}
	for _, n := range names {
		info.Variants = append(info.Variants, SumVariant{Name: n})
	}
	register(t, info)
	return true
}

// RegisterSum declares interface type I as a sum whose variants are the given struct
// (or other) types, each of which must implement I. See the package comment above.
// It panics on misuse, and returns true so it can initialize a package-level variable.
func RegisterSum[I any](variants ...VariantDef) bool {
	t := reflect.TypeFor[I]()
	if t.Kind() != reflect.Interface {
		panic(fmt.Sprintf("bsatn: sum type %s must be an interface", t))
	}
	info := SumInfo{}
	for _, v := range variants {
		if !v.typ.Implements(t) {
			panic(fmt.Sprintf("bsatn: variant %q (%s) does not implement %s", v.name, v.typ, t))
		}
		if v.typ.Kind() == reflect.Interface || v.typ.Kind() == reflect.Pointer {
			panic(fmt.Sprintf("bsatn: variant %q must be a value type, not %s", v.name, v.typ))
		}
		info.Variants = append(info.Variants, SumVariant{Name: v.name, Type: v.typ})
	}
	register(t, info)
	return true
}

func register(t reflect.Type, info SumInfo) {
	if len(info.Variants) == 0 {
		panic(fmt.Sprintf("bsatn: sum type %s needs at least one variant", t))
	}
	if len(info.Variants) > maxVariants {
		panic(fmt.Sprintf("bsatn: sum type %s has %d variants, the most allowed is %d", t, len(info.Variants), maxVariants))
	}
	seenNames := map[string]bool{}
	seenTypes := map[reflect.Type]bool{}
	for _, v := range info.Variants {
		if v.Name == "" || seenNames[v.Name] {
			panic(fmt.Sprintf("bsatn: sum type %s has an empty or duplicate variant name %q", t, v.Name))
		}
		seenNames[v.Name] = true
		if v.Type != nil && seenTypes[v.Type] {
			panic(fmt.Sprintf("bsatn: sum type %s lists variant type %s twice", t, v.Type))
		}
		seenTypes[v.Type] = true
	}
	if _, loaded := sums.LoadOrStore(t, info); loaded {
		panic(fmt.Sprintf("bsatn: sum type %s is registered twice", t))
	}
}

func encodeSum(w *Writer, v reflect.Value, info SumInfo) error {
	t := v.Type()
	if info.IsEnum {
		n := intValue(v)
		if n < 0 || n >= int64(len(info.Variants)) {
			return fmt.Errorf("bsatn: enum %s value %d is out of range, it has %d variants", t, n, len(info.Variants))
		}
		w.Tag(uint8(n))
		return nil
	}
	if v.IsNil() {
		return fmt.Errorf("bsatn: nil value for sum type %s", t)
	}
	payload := v.Elem()
	for i, variant := range info.Variants {
		if variant.Type == payload.Type() {
			w.Tag(uint8(i))
			return EncodeValue(w, payload)
		}
	}
	return fmt.Errorf("bsatn: %s is not a registered variant of %s", payload.Type(), t)
}

func decodeSum(r *Reader, v reflect.Value, info SumInfo) error {
	t := v.Type()
	tag := int(r.Tag())
	if r.Err() != nil {
		return r.Err()
	}
	if tag >= len(info.Variants) {
		err := fmt.Errorf("bsatn: invalid tag %d for sum type %s with %d variants", tag, t, len(info.Variants))
		r.Fail(err)
		return err
	}
	if info.IsEnum {
		setInt(v, int64(tag))
		return nil
	}
	payload := reflect.New(info.Variants[tag].Type).Elem()
	if err := DecodeValue(r, payload); err != nil {
		return err
	}
	v.Set(payload)
	return nil
}

func intValue(v reflect.Value) int64 {
	switch v.Kind() {
	case reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		u := v.Uint()
		if u > 1<<62 {
			return -1
		}
		return int64(u)
	default:
		return v.Int()
	}
}

func setInt(v reflect.Value, n int64) {
	switch v.Kind() {
	case reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		v.SetUint(uint64(n))
	default:
		v.SetInt(n)
	}
}
