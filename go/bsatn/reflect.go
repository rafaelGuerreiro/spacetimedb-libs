package bsatn

import (
	"fmt"
	"reflect"
)

// This file maps Go values to BSATN by reflection, so row and argument types are
// plain structs. The mapping follows SATS:
//
//	bool, intN, uintN, float32/64, string   scalars (int and uint are rejected: their size varies)
//	[]T                                     array (length prefix, then elements)
//	*T                                      option (nil is none)
//	struct                                  product of its exported fields, in order
//	[N]byte                                 N raw bytes, as Identity, ConnectionID, U256 and I256 use
//	ScheduleAt                              the ScheduleAt sum
//
// Sum types registered with RegisterSum or RegisterEnum map to SATS sums. Maps, channels and
// unregistered interfaces have no mapping. Recursive types are rejected.

var (
	scheduleAtType = reflect.TypeFor[ScheduleAt]()
	byteType       = reflect.TypeFor[byte]()
)

// Encode appends v to w.
func Encode[T any](w *Writer, v T) error {
	return EncodeValue(w, reflect.ValueOf(&v).Elem())
}

// Decode reads a T from r. Like every Reader call, it also records failures on r.
func Decode[T any](r *Reader) (T, error) {
	var v T
	if err := DecodeValue(r, reflect.ValueOf(&v).Elem()); err != nil {
		var zero T
		return zero, err
	}
	return v, nil
}

// Marshal returns the BSATN encoding of v.
func Marshal[T any](v T) ([]byte, error) {
	w := NewWriter(64)
	if err := Encode(w, v); err != nil {
		return nil, err
	}
	return w.Bytes(), nil
}

// Unmarshal decodes data, which must hold exactly one T.
func Unmarshal[T any](data []byte) (T, error) {
	r := NewReader(data)
	v, err := Decode[T](r)
	if err != nil {
		return v, err
	}
	r.ExpectEOF()
	if err := r.Err(); err != nil {
		var zero T
		return zero, err
	}
	return v, nil
}

// CheckType reports whether values of type t can be encoded, so declarations fail
// when the program starts instead of when the first row arrives.
func CheckType(t reflect.Type) error { return checkType(t, map[reflect.Type]bool{}) }

// checkType tracks the struct and sum types being checked, to reject recursion: SATS
// needs named references for that, which this mapping doesn't produce.
func checkType(t reflect.Type, visiting map[reflect.Type]bool) error {
	if info, ok := LookupSum(t); ok {
		return checkSum(t, info, visiting)
	}
	switch t.Kind() {
	case reflect.Bool, reflect.String, reflect.Float32, reflect.Float64,
		reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64,
		reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		return nil
	case reflect.Slice, reflect.Pointer:
		return checkType(t.Elem(), visiting)
	case reflect.Array:
		if t.Elem() != byteType {
			return fmt.Errorf("bsatn: unsupported array type %s: only [N]byte is supported", t)
		}
		return nil
	case reflect.Struct:
		if t == scheduleAtType {
			return nil
		}
		if visiting[t] {
			return fmt.Errorf("bsatn: recursive type %s is not supported", t)
		}
		visiting[t] = true
		defer delete(visiting, t)
		for _, f := range StructFields(t) {
			if err := checkType(f.Type, visiting); err != nil {
				return fmt.Errorf("field %s.%s: %w", t, f.Name, err)
			}
		}
		return nil
	case reflect.Interface:
		return fmt.Errorf("bsatn: interface type %s is not registered: call bsatn.RegisterSum before declaring tables that use it", t)
	case reflect.Int, reflect.Uint, reflect.Uintptr:
		return fmt.Errorf("bsatn: unsupported type %s: its size depends on the platform, use a sized integer", t)
	default:
		return fmt.Errorf("bsatn: unsupported type %s (%s)", t, t.Kind())
	}
}

func checkSum(t reflect.Type, info SumInfo, visiting map[reflect.Type]bool) error {
	if info.IsEnum {
		return nil
	}
	if visiting[t] {
		return fmt.Errorf("bsatn: recursive type %s is not supported", t)
	}
	visiting[t] = true
	defer delete(visiting, t)
	for _, variant := range info.Variants {
		if err := checkType(variant.Type, visiting); err != nil {
			return fmt.Errorf("variant %s of %s: %w", variant.Name, t, err)
		}
	}
	return nil
}

// EncodeValue appends v to w.
func EncodeValue(w *Writer, v reflect.Value) error {
	t := v.Type()
	if info, ok := LookupSum(t); ok {
		return encodeSum(w, v, info)
	}
	switch t.Kind() {
	case reflect.Bool:
		w.Bool(v.Bool())
	case reflect.Int8:
		w.I8(int8(v.Int()))
	case reflect.Int16:
		w.I16(int16(v.Int()))
	case reflect.Int32:
		w.I32(int32(v.Int()))
	case reflect.Int64:
		w.I64(v.Int())
	case reflect.Uint8:
		w.U8(uint8(v.Uint()))
	case reflect.Uint16:
		w.U16(uint16(v.Uint()))
	case reflect.Uint32:
		w.U32(uint32(v.Uint()))
	case reflect.Uint64:
		w.U64(v.Uint())
	case reflect.Float32:
		w.F32(float32(v.Float()))
	case reflect.Float64:
		w.F64(v.Float())
	case reflect.String:
		w.String(v.String())
	case reflect.Slice:
		return encodeSlice(w, v)
	case reflect.Array:
		return encodeByteArray(w, v)
	case reflect.Pointer:
		if v.IsNil() {
			w.None()
			return nil
		}
		w.Some()
		return EncodeValue(w, v.Elem())
	case reflect.Struct:
		return encodeStruct(w, v)
	default:
		return CheckType(t)
	}
	return nil
}

func encodeSlice(w *Writer, v reflect.Value) error {
	if v.Type().Elem() == byteType {
		w.ByteSlice(v.Bytes())
		return nil
	}
	w.ArrayLen(v.Len())
	for i := 0; i < v.Len(); i++ {
		if err := EncodeValue(w, v.Index(i)); err != nil {
			return err
		}
	}
	return nil
}

func encodeByteArray(w *Writer, v reflect.Value) error {
	if err := CheckType(v.Type()); err != nil {
		return err
	}
	for i := 0; i < v.Len(); i++ {
		w.U8(uint8(v.Index(i).Uint()))
	}
	return nil
}

func encodeStruct(w *Writer, v reflect.Value) error {
	t := v.Type()
	if t == scheduleAtType {
		w.ScheduleAt(v.Interface().(ScheduleAt))
		return nil
	}
	for _, f := range StructFields(t) {
		if err := EncodeValue(w, v.Field(f.Index)); err != nil {
			return fmt.Errorf("field %s.%s: %w", t, f.Name, err)
		}
	}
	return nil
}

// DecodeValue reads into v, which must be settable. Reader failures are recorded
// on r and returned.
func DecodeValue(r *Reader, v reflect.Value) error {
	t := v.Type()
	if info, ok := LookupSum(t); ok {
		if err := decodeSum(r, v, info); err != nil {
			return err
		}
		return r.Err()
	}
	switch t.Kind() {
	case reflect.Bool:
		v.SetBool(r.Bool())
	case reflect.Int8:
		v.SetInt(int64(r.I8()))
	case reflect.Int16:
		v.SetInt(int64(r.I16()))
	case reflect.Int32:
		v.SetInt(int64(r.I32()))
	case reflect.Int64:
		v.SetInt(r.I64())
	case reflect.Uint8:
		v.SetUint(uint64(r.U8()))
	case reflect.Uint16:
		v.SetUint(uint64(r.U16()))
	case reflect.Uint32:
		v.SetUint(uint64(r.U32()))
	case reflect.Uint64:
		v.SetUint(r.U64())
	case reflect.Float32:
		v.SetFloat(float64(r.F32()))
	case reflect.Float64:
		v.SetFloat(r.F64())
	case reflect.String:
		v.SetString(r.String())
	case reflect.Slice:
		if err := decodeSlice(r, v); err != nil {
			return err
		}
	case reflect.Array:
		if err := decodeByteArray(r, v); err != nil {
			return err
		}
	case reflect.Pointer:
		if err := decodeOption(r, v); err != nil {
			return err
		}
	case reflect.Struct:
		if err := decodeStruct(r, v); err != nil {
			return err
		}
	default:
		return CheckType(t)
	}
	return r.Err()
}

func decodeSlice(r *Reader, v reflect.Value) error {
	t := v.Type()
	if t.Elem() == byteType {
		raw := r.ByteSlice()
		if r.Err() == nil {
			v.SetBytes(append([]byte(nil), raw...))
		}
		return nil
	}
	n := r.ArrayLen()
	if r.Err() != nil {
		return nil
	}
	out := reflect.MakeSlice(t, n, n)
	for i := 0; i < n; i++ {
		if err := DecodeValue(r, out.Index(i)); err != nil {
			return err
		}
	}
	v.Set(out)
	return nil
}

func decodeByteArray(r *Reader, v reflect.Value) error {
	if err := CheckType(v.Type()); err != nil {
		return err
	}
	raw := r.Raw(v.Len())
	for i, b := range raw {
		v.Index(i).SetUint(uint64(b))
	}
	return nil
}

func decodeOption(r *Reader, v reflect.Value) error {
	if !r.OptionIsSome() {
		v.Set(reflect.Zero(v.Type()))
		return nil
	}
	elem := reflect.New(v.Type().Elem())
	if err := DecodeValue(r, elem.Elem()); err != nil {
		return err
	}
	v.Set(elem)
	return nil
}

func decodeStruct(r *Reader, v reflect.Value) error {
	t := v.Type()
	if t == scheduleAtType {
		v.Set(reflect.ValueOf(r.ScheduleAt()))
		return nil
	}
	for _, f := range StructFields(t) {
		if err := DecodeValue(r, v.Field(f.Index)); err != nil {
			return fmt.Errorf("field %s.%s: %w", t, f.Name, err)
		}
	}
	return nil
}
