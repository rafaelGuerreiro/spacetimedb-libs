package bindings

import (
	"fmt"
	"reflect"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// kind is the SATS AlgebraicType variant index, which is also its BSATN tag.
type kind uint8

const (
	kindRef kind = iota
	kindSum
	kindProduct
	kindArray
	kindString
	kindBool
	kindI8
	kindU8
	kindI16
	kindU16
	kindI32
	kindU32
	kindI64
	kindU64
	kindI128
	kindU128
	kindI256
	kindU256
	kindF32
	kindF64
)

// algType is a SATS AlgebraicType, derived from a Go type by typeOf.
type algType struct {
	kind   kind
	elem   *algType
	fields []algField
	ref    uint32
}

// algField is a named product element or sum variant.
type algField struct {
	name string
	typ  algType
}

func scalar(k kind) algType { return algType{kind: k} }

func product(fields ...algField) algType { return algType{kind: kindProduct, fields: fields} }

func sum(variants ...algField) algType { return algType{kind: kindSum, fields: variants} }

func array(elem algType) algType { return algType{kind: kindArray, elem: &elem} }

// option is the SATS option type: variant 0 is `some`, variant 1 is `none`.
func option(inner algType) algType {
	return sum(algField{"some", inner}, algField{"none", product()})
}

// Special types. The host and client code generators recognize them by shape,
// so the element names must not change.
var (
	identityType     = product(algField{"__identity__", scalar(kindU256)})
	connectionIDType = product(algField{"__connection_id__", scalar(kindU128)})
	timestampType    = product(algField{"__timestamp_micros_since_unix_epoch__", scalar(kindI64)})
	timeDurationType = product(algField{"__time_duration_micros__", scalar(kindI64)})
	// Variant 0 is an interval (TimeDuration), variant 1 is an absolute Time.
	scheduleAtType = sum(algField{"Interval", timeDurationType}, algField{"Time", timestampType})
)

// specialTypes maps Go types whose SATS shape differs from their Go structure.
var specialTypes = map[reflect.Type]algType{
	reflect.TypeFor[bsatn.Identity]():     identityType,
	reflect.TypeFor[bsatn.ConnectionID](): connectionIDType,
	reflect.TypeFor[bsatn.Timestamp]():    timestampType,
	reflect.TypeFor[bsatn.TimeDuration](): timeDurationType,
	reflect.TypeFor[bsatn.ScheduleAt]():   scheduleAtType,
	reflect.TypeFor[bsatn.U128]():         scalar(kindU128),
	reflect.TypeFor[bsatn.I128]():         scalar(kindI128),
	reflect.TypeFor[bsatn.U256]():         scalar(kindU256),
	reflect.TypeFor[bsatn.I256]():         scalar(kindI256),
}

var scalarKinds = map[reflect.Kind]kind{
	reflect.Bool:    kindBool,
	reflect.String:  kindString,
	reflect.Int8:    kindI8,
	reflect.Int16:   kindI16,
	reflect.Int32:   kindI32,
	reflect.Int64:   kindI64,
	reflect.Uint8:   kindU8,
	reflect.Uint16:  kindU16,
	reflect.Uint32:  kindU32,
	reflect.Uint64:  kindU64,
	reflect.Float32: kindF32,
	reflect.Float64: kindF64,
}

// typeOf derives the SATS type of Go type t, using the same rules as the bsatn codec.
//
// The host requires every product and sum that isn't one of its special types to be a
// named entry in the typespace, used by reference. So structs, enums and sums become
// refs; scalars, arrays, options and the special types stay inline.
func typeOf(t reflect.Type) (algType, error) {
	if err := bsatn.CheckType(t); err != nil {
		return algType{}, err
	}
	if special, ok := specialTypes[t]; ok {
		return special, nil
	}
	if _, ok := bsatn.LookupSum(t); ok {
		return refTo(t)
	}
	if k, ok := scalarKinds[t.Kind()]; ok {
		return scalar(k), nil
	}
	switch t.Kind() {
	case reflect.Slice:
		elem, err := typeOf(t.Elem())
		if err != nil {
			return algType{}, err
		}
		return array(elem), nil
	case reflect.Pointer:
		elem, err := typeOf(t.Elem())
		if err != nil {
			return algType{}, err
		}
		return option(elem), nil
	case reflect.Struct:
		return refTo(t)
	default:
		// CheckType accepted it, so a mapping is missing here. Fail loudly rather than guess.
		return algType{}, fmt.Errorf("spacetimedb: no SATS type for %s", t)
	}
}

func refTo(t reflect.Type) (algType, error) {
	ref, err := namedRef(t)
	if err != nil {
		return algType{}, err
	}
	return algType{kind: kindRef, ref: ref}, nil
}

// namedRef returns the typespace reference for struct, enum or sum type t, adding it
// under its Go type name on first use. Types are shared by identity, so a table's row
// type, a view's row type and a nested field of the same type all point at one entry.
func namedRef(t reflect.Type) (uint32, error) {
	if ref, ok := registry.namedRefs[t]; ok {
		return ref, nil
	}
	name := t.Name()
	if name == "" {
		return 0, fmt.Errorf("type %s has no name: SpacetimeDB needs a name for each struct, so declare it as a named type", t)
	}
	for _, e := range registry.typespace {
		if e.name == name {
			return 0, fmt.Errorf("two different Go types are both named %q (%s and %s); rename one", name, e.goType, t)
		}
	}
	var body algType
	var err error
	if info, ok := bsatn.LookupSum(t); ok {
		body, err = sumBody(t, info)
	} else {
		body, err = productOf(t)
	}
	if err != nil {
		return 0, err
	}
	registry.typespace = append(registry.typespace, typeEntry{name: name, goType: t, typ: body})
	ref := uint32(len(registry.typespace) - 1)
	if registry.namedRefs == nil {
		registry.namedRefs = map[reflect.Type]uint32{}
	}
	registry.namedRefs[t] = ref
	return ref, nil
}

// sumBody builds the sum for a type registered with bsatn.RegisterSum or RegisterEnum.
func sumBody(t reflect.Type, info bsatn.SumInfo) (algType, error) {
	variants := make([]algField, len(info.Variants))
	for i, v := range info.Variants {
		payload := product() // enum variants carry no data
		if v.Type != nil {
			var err error
			if payload, err = typeOf(v.Type); err != nil {
				return algType{}, fmt.Errorf("variant %s of %s: %w", v.Name, t, err)
			}
		}
		variants[i] = algField{name: v.Name, typ: payload}
	}
	return sum(variants...), nil
}

// productOf builds the inline product of a struct's exported fields.
func productOf(t reflect.Type) (algType, error) {
	fields := bsatn.StructFields(t)
	out := make([]algField, len(fields))
	for i, f := range fields {
		ft, err := typeOf(f.Type)
		if err != nil {
			return algType{}, fmt.Errorf("field %s.%s: %w", t, f.Name, err)
		}
		out[i] = algField{name: f.Name, typ: ft}
	}
	return product(out...), nil
}

func (t algType) encode(w *bsatn.Writer) {
	w.Tag(uint8(t.kind))
	switch t.kind {
	case kindRef:
		w.U32(t.ref)
	case kindArray:
		t.elem.encode(w)
	case kindSum, kindProduct:
		encodeFields(w, t.fields)
	}
}

// encodeFields writes a Vec<ProductTypeElement> (or Vec<SumTypeVariant>), whose
// layout is identical: an optional name followed by the element type.
func encodeFields(w *bsatn.Writer, fields []algField) {
	w.ArrayLen(len(fields))
	for _, f := range fields {
		w.Some()
		w.String(f.name)
		f.typ.encode(w)
	}
}

// equal compares types structurally by their encoding.
func (t algType) equal(other algType) bool {
	a, b := bsatn.NewWriter(32), bsatn.NewWriter(32)
	t.encode(a)
	other.encode(b)
	return string(a.Bytes()) == string(b.Bytes())
}
