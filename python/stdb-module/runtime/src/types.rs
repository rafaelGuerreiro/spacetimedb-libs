//! Column types and their BSATN encoding.
//!
//! Python hands over a type descriptor: a name such as `"u32"`, or `("array", inner)` / `("option", inner)`.
//! Encoding is done here, in one place, and checked against `spacetimedb-sats` in the tests.

use rustpython_vm::{
    AsObject, PyObjectRef, PyResult, VirtualMachine,
    builtins::{PyList, PyStr, PyTuple},
};
use spacetimedb_lib::AlgebraicType;

/// Range-checked little-endian bytes of a Python int. The error names the value and the column type.
macro_rules! int_le_bytes {
    ($ty:ty, $vm:expr, $value:expr) => {{
        let index = $value.try_index($vm)?;
        let big = index.as_bigint();
        <$ty>::try_from(big)
            .map_err(|_| $vm.new_overflow_error(format!("{big} is out of range for {}", stringify!($ty))))?
            .to_le_bytes()
    }};
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Bool,
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Str,
    Array(Box<Ty>),
    Option(Box<Ty>),
}

impl Ty {
    pub fn parse(vm: &VirtualMachine, desc: &PyObjectRef) -> PyResult<Ty> {
        if let Some(name) = desc.downcast_ref::<PyStr>() {
            let name = name.to_string_lossy();
            return Ty::from_name(&name).ok_or_else(|| vm.new_value_error(format!("unknown type name {name:?}")));
        }
        let Some(tuple) = desc.downcast_ref::<PyTuple>() else {
            return Err(vm.new_type_error(format!("type descriptor must be a str or tuple, got {}", desc.class().name())));
        };
        let [kind, inner] = tuple.as_slice() else {
            return Err(vm.new_value_error(format!("composite type descriptor needs 2 items, got {}", tuple.len())));
        };
        let inner = Box::new(Ty::parse(vm, inner)?);
        match kind
            .downcast_ref::<PyStr>()
            .map(|k| k.to_string_lossy().into_owned())
            .as_deref()
        {
            Some("array") => Ok(Ty::Array(inner)),
            Some("option") => Ok(Ty::Option(inner)),
            _ => Err(vm.new_value_error(format!("unknown composite type {kind:?}, expected \"array\" or \"option\""))),
        }
    }

    fn from_name(name: &str) -> Option<Ty> {
        Some(match name {
            "bool" => Ty::Bool,
            "u8" => Ty::U8,
            "u16" => Ty::U16,
            "u32" => Ty::U32,
            "u64" => Ty::U64,
            "i8" => Ty::I8,
            "i16" => Ty::I16,
            "i32" => Ty::I32,
            "i64" => Ty::I64,
            "f32" => Ty::F32,
            "f64" => Ty::F64,
            "string" => Ty::Str,
            _ => return None,
        })
    }

    pub fn algebraic(&self) -> AlgebraicType {
        match self {
            Ty::Bool => AlgebraicType::Bool,
            Ty::U8 => AlgebraicType::U8,
            Ty::U16 => AlgebraicType::U16,
            Ty::U32 => AlgebraicType::U32,
            Ty::U64 => AlgebraicType::U64,
            Ty::I8 => AlgebraicType::I8,
            Ty::I16 => AlgebraicType::I16,
            Ty::I32 => AlgebraicType::I32,
            Ty::I64 => AlgebraicType::I64,
            Ty::F32 => AlgebraicType::F32,
            Ty::F64 => AlgebraicType::F64,
            Ty::Str => AlgebraicType::String,
            Ty::Array(inner) => AlgebraicType::array(inner.algebraic()),
            Ty::Option(inner) => AlgebraicType::option(inner.algebraic()),
        }
    }

    pub fn encode(&self, vm: &VirtualMachine, value: &PyObjectRef, out: &mut Vec<u8>) -> PyResult<()> {
        match self {
            Ty::Bool => out.push(u8::from(encode_bool(vm, value)?)),
            Ty::U8 => out.extend(int_le_bytes!(u8, vm, value)),
            Ty::U16 => out.extend(int_le_bytes!(u16, vm, value)),
            Ty::U32 => out.extend(int_le_bytes!(u32, vm, value)),
            Ty::U64 => out.extend(int_le_bytes!(u64, vm, value)),
            Ty::I8 => out.extend(int_le_bytes!(i8, vm, value)),
            Ty::I16 => out.extend(int_le_bytes!(i16, vm, value)),
            Ty::I32 => out.extend(int_le_bytes!(i32, vm, value)),
            Ty::I64 => out.extend(int_le_bytes!(i64, vm, value)),
            Ty::F32 => out.extend((value.try_float(vm)?.to_f64() as f32).to_le_bytes()),
            Ty::F64 => out.extend(value.try_float(vm)?.to_f64().to_le_bytes()),
            Ty::Str => encode_str(vm, value, out)?,
            Ty::Array(inner) => encode_array(vm, inner, value, out)?,
            Ty::Option(inner) => {
                if vm.is_none(value) {
                    // `option` is the sum `some | none`, and `none` is the second variant.
                    out.push(1);
                } else {
                    out.push(0);
                    inner.encode(vm, value, out)?;
                }
            },
        }
        Ok(())
    }

    pub fn decode(&self, vm: &VirtualMachine, input: &mut &[u8]) -> PyResult<PyObjectRef> {
        let ctx = &vm.ctx;
        Ok(match self {
            Ty::Bool => ctx.new_bool(take::<1>(vm, input)?[0] != 0).into(),
            Ty::U8 => ctx.new_int(u8::from_le_bytes(take(vm, input)?)).into(),
            Ty::U16 => ctx.new_int(u16::from_le_bytes(take(vm, input)?)).into(),
            Ty::U32 => ctx.new_int(u32::from_le_bytes(take(vm, input)?)).into(),
            Ty::U64 => ctx.new_int(u64::from_le_bytes(take(vm, input)?)).into(),
            Ty::I8 => ctx.new_int(i8::from_le_bytes(take(vm, input)?)).into(),
            Ty::I16 => ctx.new_int(i16::from_le_bytes(take(vm, input)?)).into(),
            Ty::I32 => ctx.new_int(i32::from_le_bytes(take(vm, input)?)).into(),
            Ty::I64 => ctx.new_int(i64::from_le_bytes(take(vm, input)?)).into(),
            Ty::F32 => ctx.new_float(f64::from(f32::from_le_bytes(take(vm, input)?))).into(),
            Ty::F64 => ctx.new_float(f64::from_le_bytes(take(vm, input)?)).into(),
            Ty::Str => decode_str(vm, input)?,
            Ty::Array(inner) => {
                let len = u32::from_le_bytes(take(vm, input)?);
                let mut items = Vec::new();
                for _ in 0..len {
                    items.push(inner.decode(vm, input)?);
                }
                ctx.new_list(items).into()
            },
            Ty::Option(inner) => match take::<1>(vm, input)?[0] {
                0 => inner.decode(vm, input)?,
                1 => ctx.none(),
                tag => return Err(vm.new_value_error(format!("invalid option tag {tag}, expected 0 or 1"))),
            },
        })
    }
}

fn encode_bool(vm: &VirtualMachine, value: &PyObjectRef) -> PyResult<bool> {
    if !value.fast_isinstance(vm.ctx.types.bool_type) {
        return Err(vm.new_type_error(format!("expected bool, got {}", value.class().name())));
    }
    value.clone().try_into_value(vm)
}

fn encode_str(vm: &VirtualMachine, value: &PyObjectRef, out: &mut Vec<u8>) -> PyResult<()> {
    let Some(text) = value.downcast_ref::<PyStr>() else {
        return Err(vm.new_type_error(format!("expected str, got {}", value.class().name())));
    };
    let Some(text) = text.to_str() else {
        return Err(vm.new_value_error("str contains lone surrogates and cannot be encoded as UTF-8"));
    };
    write_len(vm, text.len(), out)?;
    out.extend(text.as_bytes());
    Ok(())
}

fn encode_array(vm: &VirtualMachine, inner: &Ty, value: &PyObjectRef, out: &mut Vec<u8>) -> PyResult<()> {
    let items: Vec<PyObjectRef> = if let Some(list) = value.downcast_ref::<PyList>() {
        list.borrow_vec().to_vec()
    } else if let Some(tuple) = value.downcast_ref::<PyTuple>() {
        tuple.as_slice().to_vec()
    } else {
        return Err(vm.new_type_error(format!("expected list, got {}", value.class().name())));
    };
    write_len(vm, items.len(), out)?;
    items.iter().try_for_each(|item| inner.encode(vm, item, out))
}

fn write_len(vm: &VirtualMachine, len: usize, out: &mut Vec<u8>) -> PyResult<()> {
    let len = u32::try_from(len).map_err(|_| vm.new_overflow_error(format!("length {len} does not fit in a u32")))?;
    out.extend(len.to_le_bytes());
    Ok(())
}

fn take<const N: usize>(vm: &VirtualMachine, input: &mut &[u8]) -> PyResult<[u8; N]> {
    let Some((head, rest)) = input.split_first_chunk::<N>() else {
        return Err(vm.new_value_error(format!("truncated BSATN: needed {N} bytes, {} left", input.len())));
    };
    *input = rest;
    Ok(*head)
}

fn decode_str(vm: &VirtualMachine, input: &mut &[u8]) -> PyResult<PyObjectRef> {
    let len = u32::from_le_bytes(take(vm, input)?) as usize;
    if input.len() < len {
        return Err(vm.new_value_error(format!("truncated BSATN: string needs {len} bytes, {} left", input.len())));
    }
    let (bytes, rest) = input.split_at(len);
    *input = rest;
    let text = std::str::from_utf8(bytes).map_err(|e| vm.new_value_error(format!("string is not UTF-8: {e}")))?;
    Ok(vm.ctx.new_str(text).into())
}

#[cfg(test)]
mod tests {
    use rustpython_vm::{Interpreter, PyObjectRef, VirtualMachine};
    use spacetimedb_lib::bsatn;

    use super::*;

    fn with_vm<R>(f: impl FnOnce(&VirtualMachine) -> R) -> R {
        Interpreter::without_stdlib(Default::default()).enter(f)
    }

    fn eval(vm: &VirtualMachine, source: &str) -> PyObjectRef {
        vm.run_block_expr(vm.new_scope_with_builtins(), source).unwrap()
    }

    fn encode(ty: &Ty, source: &str) -> Vec<u8> {
        with_vm(|vm| {
            let mut out = Vec::new();
            ty.encode(vm, &eval(vm, source), &mut out).unwrap();
            out
        })
    }

    fn encode_error(ty: &Ty, source: &str) -> String {
        with_vm(|vm| {
            let error = ty.encode(vm, &eval(vm, source), &mut Vec::new()).unwrap_err();
            format!(
                "{}: {}",
                error.class().name(),
                error.as_object().str(vm).unwrap().to_string_lossy()
            )
        })
    }

    fn round_trip(ty: &Ty, source: &str) -> String {
        with_vm(|vm| {
            let mut bytes = Vec::new();
            ty.encode(vm, &eval(vm, source), &mut bytes).unwrap();
            let mut input = bytes.as_slice();
            let decoded = ty.decode(vm, &mut input).unwrap();
            assert!(input.is_empty(), "decode left {} bytes", input.len());
            decoded.repr(vm).unwrap().to_string_lossy().into_owned()
        })
    }

    #[test]
    fn numbers_match_sats() {
        assert_eq!(encode(&Ty::U8, "200"), bsatn::to_vec(&200u8).unwrap());
        assert_eq!(encode(&Ty::U16, "65000"), bsatn::to_vec(&65000u16).unwrap());
        assert_eq!(encode(&Ty::U32, "4000000000"), bsatn::to_vec(&4_000_000_000u32).unwrap());
        assert_eq!(encode(&Ty::U64, "2**64 - 1"), bsatn::to_vec(&u64::MAX).unwrap());
        assert_eq!(encode(&Ty::I8, "-100"), bsatn::to_vec(&-100i8).unwrap());
        assert_eq!(encode(&Ty::I16, "-30000"), bsatn::to_vec(&-30000i16).unwrap());
        assert_eq!(encode(&Ty::I32, "-2000000000"), bsatn::to_vec(&-2_000_000_000i32).unwrap());
        assert_eq!(encode(&Ty::I64, "-2**63"), bsatn::to_vec(&i64::MIN).unwrap());
        assert_eq!(encode(&Ty::F32, "1.5"), bsatn::to_vec(&1.5f32).unwrap());
        assert_eq!(encode(&Ty::F64, "-2.25"), bsatn::to_vec(&-2.25f64).unwrap());
        assert_eq!(encode(&Ty::Bool, "True"), bsatn::to_vec(&true).unwrap());
    }

    #[test]
    fn strings_arrays_and_options_match_sats() {
        assert_eq!(encode(&Ty::Str, "'héllo'"), bsatn::to_vec(&"héllo".to_string()).unwrap());
        let strings = Ty::Array(Box::new(Ty::Str));
        assert_eq!(
            encode(&strings, "['a', 'bc']"),
            bsatn::to_vec(&vec!["a".to_string(), "bc".to_string()]).unwrap()
        );
        let option = Ty::Option(Box::new(Ty::U32));
        assert_eq!(encode(&option, "7"), bsatn::to_vec(&Some(7u32)).unwrap());
        assert_eq!(encode(&option, "None"), bsatn::to_vec(&None::<u32>).unwrap());
    }

    #[test]
    fn values_survive_a_round_trip() {
        assert_eq!(round_trip(&Ty::U64, "2**64 - 1"), "18446744073709551615");
        assert_eq!(round_trip(&Ty::I8, "-5"), "-5");
        assert_eq!(round_trip(&Ty::Str, "'héllo'"), "'héllo'");
        assert_eq!(round_trip(&Ty::Bool, "False"), "False");
        assert_eq!(
            round_trip(&Ty::Array(Box::new(Ty::Option(Box::new(Ty::Str)))), "['a', None]"),
            "['a', None]"
        );
    }

    #[test]
    fn out_of_range_int_is_an_overflow_error_naming_the_value_and_type() {
        assert_eq!(encode_error(&Ty::U8, "256"), "OverflowError: 256 is out of range for u8");
        assert_eq!(encode_error(&Ty::U32, "-1"), "OverflowError: -1 is out of range for u32");
    }

    #[test]
    fn wrong_python_type_is_a_type_error() {
        assert_eq!(encode_error(&Ty::Bool, "1"), "TypeError: expected bool, got int");
        assert_eq!(encode_error(&Ty::Str, "5"), "TypeError: expected str, got int");
        assert_eq!(
            encode_error(&Ty::Array(Box::new(Ty::U8)), "'abc'"),
            "TypeError: expected list, got str"
        );
    }

    #[test]
    fn truncated_input_is_a_value_error_not_a_panic() {
        with_vm(|vm| {
            let mut input: &[u8] = &[1, 2];
            let error = Ty::U32.decode(vm, &mut input).unwrap_err();
            assert_eq!(error.class().name().to_string(), "ValueError");
        });
    }

    #[test]
    fn descriptors_parse_from_python() {
        with_vm(|vm| {
            let desc = eval(vm, "('array', ('option', 'u32'))");
            let ty = Ty::parse(vm, &desc).unwrap();
            assert_eq!(ty, Ty::Array(Box::new(Ty::Option(Box::new(Ty::U32)))));
            assert!(Ty::parse(vm, &eval(vm, "'nope'")).is_err());
            assert!(Ty::parse(vm, &eval(vm, "('set', 'u8')")).is_err());
        });
    }
}
