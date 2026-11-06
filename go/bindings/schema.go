package bindings

import "github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"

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

// Type describes the SATS type of a column or reducer parameter.
// Build one from the predeclared scalars and the Array, Option, Product and Sum constructors.
type Type struct {
	kind   kind
	elem   *Type
	fields []Field
	ref    uint32
}

// Field is a named product element or sum variant.
type Field struct {
	Name string
	Type Type
}

// Col is shorthand for a named Field, mainly used to declare table columns and reducer parameters.
func Col(name string, t Type) Field { return Field{Name: name, Type: t} }

// Scalar types.
var (
	String = Type{kind: kindString}
	Bool   = Type{kind: kindBool}
	I8     = Type{kind: kindI8}
	U8     = Type{kind: kindU8}
	I16    = Type{kind: kindI16}
	U16    = Type{kind: kindU16}
	I32    = Type{kind: kindI32}
	U32    = Type{kind: kindU32}
	I64    = Type{kind: kindI64}
	U64    = Type{kind: kindU64}
	I128   = Type{kind: kindI128}
	U128   = Type{kind: kindU128}
	I256   = Type{kind: kindI256}
	U256   = Type{kind: kindU256}
	F32    = Type{kind: kindF32}
	F64    = Type{kind: kindF64}
)

// Special types. The host and client code generators recognize them by shape,
// so the element names must not change.
var (
	// IdentityType is the type of bsatn.Identity.
	IdentityType = Product(Col("__identity__", U256))
	// ConnectionIDType is the type of bsatn.ConnectionID.
	ConnectionIDType = Product(Col("__connection_id__", U128))
	// TimestampType is the type of bsatn.Timestamp.
	TimestampType = Product(Col("__timestamp_micros_since_unix_epoch__", I64))
	// TimeDurationType is the type of bsatn.TimeDuration.
	TimeDurationType = Product(Col("__time_duration_micros__", I64))
	// ScheduleAtType is the type of a scheduled table's schedule column.
	// Variant 0 is an interval (TimeDuration), variant 1 is an absolute Time.
	ScheduleAtType = Sum(Col("Interval", TimeDurationType), Col("Time", TimestampType))
)

// Unit is the empty product type.
var Unit = Product()

// Array returns the type of arrays of elem.
func Array(elem Type) Type { return Type{kind: kindArray, elem: &elem} }

// Option returns the SATS option type: variant 0 is `some`, variant 1 is `none`.
func Option(inner Type) Type { return Sum(Col("some", inner), Col("none", Unit)) }

// Product returns a product (struct) type with the given fields in order.
func Product(fields ...Field) Type { return Type{kind: kindProduct, fields: fields} }

// Sum returns a sum (tagged union) type with the given variants in tag order.
func Sum(variants ...Field) Type { return Type{kind: kindSum, fields: variants} }

func (t Type) encode(w *bsatn.Writer) {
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
func encodeFields(w *bsatn.Writer, fields []Field) {
	w.ArrayLen(len(fields))
	for _, f := range fields {
		w.Some()
		w.String(f.Name)
		f.Type.encode(w)
	}
}
