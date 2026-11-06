//! Column types and their BSATN encoding.
//!
//! Python hands over a type descriptor: a name such as `"u32"`, `("array", inner)`, `("option", inner)` or
//! `("row", table)`. Ids and times cross as bytes and ints, and Python wraps them in classes.
//! Encoding is done here, in one place, and checked against `spacetimedb-sats` in the tests.

use std::collections::HashMap;

use rustpython_vm::{
    AsObject, PyObjectRef, PyResult, VirtualMachine,
    builtins::{PyBytes, PyList, PyStr, PyTuple},
};
use spacetimedb_lib::{AlgebraicType, ScheduleAt, sats::AlgebraicTypeRef};

const IDENTITY_SIZE: usize = 32;
const CONNECTION_ID_SIZE: usize = 16;
// The variants of `ScheduleAt`, in declaration order: `Interval` is tag 0 and `Time` is tag 1.
const SCHEDULE_AT_INTERVAL: u8 = 0;
const SCHEDULE_AT_TIME: u8 = 1;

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
    Identity,
    ConnectionId,
    Timestamp,
    TimeDuration,
    ScheduleAt,
    Array(Box<Ty>),
    Option(Box<Ty>),
    /// A row of a table, as a tuple. Only reducer parameters can have this type.
    Row {
        table: String,
        columns: Vec<Ty>,
    },
}

/// Finds the column types of a table by name, for `("row", table)` descriptors.
pub type RowLookup<'a> = &'a dyn Fn(&str) -> Option<Vec<Ty>>;

impl Ty {
    pub fn parse(vm: &VirtualMachine, desc: &PyObjectRef, rows: RowLookup) -> PyResult<Ty> {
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
        let kind = kind.downcast_ref::<PyStr>().map(|k| k.to_string_lossy().into_owned());
        match kind.as_deref() {
            Some("array") => Ok(Ty::Array(Box::new(Ty::parse(vm, inner, rows)?))),
            Some("option") => Ok(Ty::Option(Box::new(Ty::parse(vm, inner, rows)?))),
            Some("row") => {
                let table: String = inner.try_to_value(vm)?;
                let columns =
                    rows(&table).ok_or_else(|| vm.new_value_error(format!("no table named {table:?} for a row type")))?;
                Ok(Ty::Row { table, columns })
            },
            _ => Err(vm.new_value_error(format!(
                "unknown composite type {kind:?}, expected \"array\", \"option\" or \"row\""
            ))),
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
            "identity" => Ty::Identity,
            "connection_id" => Ty::ConnectionId,
            "timestamp" => Ty::Timestamp,
            "time_duration" => Ty::TimeDuration,
            "schedule_at" => Ty::ScheduleAt,
            _ => return None,
        })
    }

    /// `rows` maps a table name to its registered type, for `Row`.
    pub fn algebraic(&self, rows: &HashMap<String, AlgebraicTypeRef>) -> AlgebraicType {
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
            Ty::Identity => AlgebraicType::identity(),
            Ty::ConnectionId => AlgebraicType::connection_id(),
            Ty::Timestamp => AlgebraicType::timestamp(),
            Ty::TimeDuration => AlgebraicType::time_duration(),
            Ty::ScheduleAt => ScheduleAt::get_type(),
            Ty::Array(inner) => AlgebraicType::array(inner.algebraic(rows)),
            Ty::Option(inner) => AlgebraicType::option(inner.algebraic(rows)),
            Ty::Row { table, .. } => AlgebraicType::Ref(rows[table]),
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
            Ty::I64 | Ty::Timestamp | Ty::TimeDuration => out.extend(int_le_bytes!(i64, vm, value)),
            Ty::F32 => out.extend((value.try_float(vm)?.to_f64() as f32).to_le_bytes()),
            Ty::F64 => out.extend(value.try_float(vm)?.to_f64().to_le_bytes()),
            Ty::Str => encode_str(vm, value, out)?,
            Ty::Identity => encode_fixed_bytes(vm, value, IDENTITY_SIZE, "identity", out)?,
            Ty::ConnectionId => encode_fixed_bytes(vm, value, CONNECTION_ID_SIZE, "connection id", out)?,
            Ty::ScheduleAt => encode_schedule_at(vm, value, out)?,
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
            Ty::Row { table, columns } => encode_row(vm, table, columns, value, out)?,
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
            Ty::I64 | Ty::Timestamp | Ty::TimeDuration => ctx.new_int(i64::from_le_bytes(take(vm, input)?)).into(),
            Ty::F32 => ctx.new_float(f64::from(f32::from_le_bytes(take(vm, input)?))).into(),
            Ty::F64 => ctx.new_float(f64::from_le_bytes(take(vm, input)?)).into(),
            Ty::Str => decode_str(vm, input)?,
            Ty::Identity => ctx.new_bytes(take::<IDENTITY_SIZE>(vm, input)?.to_vec()).into(),
            Ty::ConnectionId => ctx.new_bytes(take::<CONNECTION_ID_SIZE>(vm, input)?.to_vec()).into(),
            Ty::ScheduleAt => decode_schedule_at(vm, input)?,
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
            Ty::Row { columns, .. } => {
                let mut cells = Vec::with_capacity(columns.len());
                for column in columns {
                    cells.push(column.decode(vm, input)?);
                }
                ctx.new_tuple(cells).into()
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

fn encode_fixed_bytes(vm: &VirtualMachine, value: &PyObjectRef, size: usize, what: &str, out: &mut Vec<u8>) -> PyResult<()> {
    let Some(bytes) = value.downcast_ref::<PyBytes>() else {
        return Err(vm.new_type_error(format!("expected bytes for a {what}, got {}", value.class().name())));
    };
    if bytes.as_bytes().len() != size {
        return Err(vm.new_value_error(format!("a {what} is {size} bytes, got {}", bytes.as_bytes().len())));
    }
    out.extend(bytes.as_bytes());
    Ok(())
}

/// `ScheduleAt` crosses as `("interval" | "time", micros)`.
fn encode_schedule_at(vm: &VirtualMachine, value: &PyObjectRef, out: &mut Vec<u8>) -> PyResult<()> {
    let Some(tuple) = value.downcast_ref::<PyTuple>() else {
        return Err(vm.new_type_error(format!(
            "expected a (kind, micros) tuple for ScheduleAt, got {}",
            value.class().name()
        )));
    };
    let [kind, micros] = tuple.as_slice() else {
        return Err(vm.new_value_error(format!("ScheduleAt needs (kind, micros), got {} items", tuple.len())));
    };
    let kind: String = kind.try_to_value(vm)?;
    out.push(match kind.as_str() {
        "interval" => SCHEDULE_AT_INTERVAL,
        "time" => SCHEDULE_AT_TIME,
        other => {
            return Err(vm.new_value_error(format!(
                "unknown ScheduleAt kind {other:?}, expected \"interval\" or \"time\""
            )));
        },
    });
    out.extend(int_le_bytes!(i64, vm, micros));
    Ok(())
}

fn decode_schedule_at(vm: &VirtualMachine, input: &mut &[u8]) -> PyResult<PyObjectRef> {
    let kind = match take::<1>(vm, input)?[0] {
        SCHEDULE_AT_INTERVAL => "interval",
        SCHEDULE_AT_TIME => "time",
        tag => return Err(vm.new_value_error(format!("invalid ScheduleAt tag {tag}, expected 0 or 1"))),
    };
    let micros = i64::from_le_bytes(take(vm, input)?);
    Ok(vm
        .ctx
        .new_tuple(vec![vm.ctx.new_str(kind).into(), vm.ctx.new_int(micros).into()])
        .into())
}

fn encode_row(vm: &VirtualMachine, table: &str, columns: &[Ty], value: &PyObjectRef, out: &mut Vec<u8>) -> PyResult<()> {
    let cells: Vec<PyObjectRef> = value.try_to_value(vm)?;
    if cells.len() != columns.len() {
        return Err(vm.new_value_error(format!(
            "table {table:?} has {} columns, got a row of {}",
            columns.len(),
            cells.len()
        )));
    }
    columns
        .iter()
        .zip(&cells)
        .try_for_each(|(column, cell)| column.encode(vm, cell, out))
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
    use rustpython_vm::{Interpreter, PyObjectRef, VirtualMachine, builtins::PyBytes};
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
    fn ids_times_and_schedule_at_match_sats() {
        let identity_bytes: Vec<u8> = (1..=32).collect();
        let source = format!("bytes({:?})", identity_bytes);
        let identity = spacetimedb_lib::Identity::from_byte_array(identity_bytes.clone().try_into().unwrap());
        assert_eq!(encode(&Ty::Identity, &source), bsatn::to_vec(&identity).unwrap());
        assert_eq!(
            encode(&Ty::Timestamp, "1_700_000_000_000_000"),
            bsatn::to_vec(&spacetimedb_lib::Timestamp::from_micros_since_unix_epoch(
                1_700_000_000_000_000
            ))
            .unwrap()
        );
        assert_eq!(
            encode(&Ty::TimeDuration, "-5"),
            bsatn::to_vec(&spacetimedb_lib::TimeDuration::from_micros(-5)).unwrap()
        );
        assert_eq!(
            encode(&Ty::ScheduleAt, "('interval', 9)"),
            bsatn::to_vec(&ScheduleAt::Interval(spacetimedb_lib::TimeDuration::from_micros(9))).unwrap()
        );
        assert_eq!(
            encode(&Ty::ScheduleAt, "('time', 7)"),
            bsatn::to_vec(&ScheduleAt::Time(spacetimedb_lib::Timestamp::from_micros_since_unix_epoch(7))).unwrap()
        );
    }

    #[test]
    fn special_types_have_the_special_algebraic_types() {
        let rows = HashMap::new();
        assert_eq!(Ty::Identity.algebraic(&rows), AlgebraicType::identity());
        assert_eq!(Ty::ConnectionId.algebraic(&rows), AlgebraicType::connection_id());
        assert_eq!(Ty::Timestamp.algebraic(&rows), AlgebraicType::timestamp());
        assert_eq!(Ty::TimeDuration.algebraic(&rows), AlgebraicType::time_duration());
        assert_eq!(Ty::ScheduleAt.algebraic(&rows), ScheduleAt::get_type());
    }

    #[test]
    fn ids_must_be_bytes_of_the_exact_size() {
        assert_eq!(
            encode_error(&Ty::Identity, "bytes(3)"),
            "ValueError: a identity is 32 bytes, got 3"
        );
        assert_eq!(
            encode_error(&Ty::ConnectionId, "'abc'"),
            "TypeError: expected bytes for a connection id, got str"
        );
    }

    #[test]
    fn schedule_at_rejects_an_unknown_kind() {
        assert!(encode_error(&Ty::ScheduleAt, "('later', 1)").starts_with("ValueError: unknown ScheduleAt kind"));
    }

    #[test]
    fn special_values_survive_a_round_trip() {
        assert_eq!(round_trip(&Ty::Timestamp, "42"), "42");
        assert_eq!(round_trip(&Ty::ScheduleAt, "('time', 7)"), "('time', 7)");
        assert_eq!(round_trip(&Ty::ScheduleAt, "('interval', -2)"), "('interval', -2)");
    }

    #[test]
    fn identity_decodes_to_the_same_bytes() {
        with_vm(|vm| {
            let bytes: Vec<u8> = (0..32).collect();
            let mut input = bytes.as_slice();
            let decoded = Ty::Identity.decode(vm, &mut input).unwrap();
            assert_eq!(decoded.downcast_ref::<PyBytes>().unwrap().as_bytes(), bytes.as_slice());
        });
    }

    #[test]
    fn rows_encode_as_their_columns_in_order() {
        with_vm(|vm| {
            let ty = Ty::Row {
                table: "t".into(),
                columns: vec![Ty::U8, Ty::Str],
            };
            let mut out = Vec::new();
            ty.encode(vm, &eval(vm, "(7, 'ab')"), &mut out).unwrap();
            assert_eq!(out, [7, 2, 0, 0, 0, b'a', b'b']);
            let mut input = out.as_slice();
            let decoded = ty.decode(vm, &mut input).unwrap();
            assert_eq!(decoded.repr(vm).unwrap().to_string_lossy(), "(7, 'ab')");
        });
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
            let ty = Ty::parse(vm, &desc, &|_| None).unwrap();
            assert_eq!(ty, Ty::Array(Box::new(Ty::Option(Box::new(Ty::U32)))));
            assert!(Ty::parse(vm, &eval(vm, "'nope'"), &|_| None).is_err());
            assert!(Ty::parse(vm, &eval(vm, "('set', 'u8')"), &|_| None).is_err());
            assert!(Ty::parse(vm, &eval(vm, "('row', 'missing')"), &|_| None).is_err());
        });
    }
}
