//! The native `_stdb_host` module: the only way Python code reaches the SpacetimeDB host.
//!
//! Rows cross this boundary as plain tuples in column order. Encoding to BSATN happens here.

use std::{cell::RefCell, rc::Rc};

use rustpython_vm::{AsObject, PyObjectRef, PyResult, VirtualMachine, builtins::PyBaseExceptionRef};
use spacetimedb_bindings_sys as sys;

use crate::{
    rng,
    schema::{Schema, TableDef},
};

thread_local! {
    static SCHEMA: RefCell<Option<Rc<Schema>>> = const { RefCell::new(None) };
}

pub fn set_schema(schema: Rc<Schema>) {
    SCHEMA.with_borrow_mut(|slot| *slot = Some(schema));
}

pub fn schema() -> Option<Rc<Schema>> {
    SCHEMA.with_borrow(Clone::clone)
}

fn table_def(vm: &VirtualMachine, name: &str) -> PyResult<(Rc<Schema>, usize)> {
    let schema = schema().ok_or_else(|| vm.new_runtime_error("table access before the module schema was loaded"))?;
    let index = schema
        .tables
        .iter()
        .position(|table| table.name == name)
        .ok_or_else(|| vm.new_key_error(vm.ctx.new_str(format!("no table named {name:?} in this module")).into()))?;
    Ok((schema, index))
}

/// Same exception class, with where it happened in front of the message.
fn with_context(vm: &VirtualMachine, error: &PyBaseExceptionRef, context: String) -> PyBaseExceptionRef {
    let message = error
        .as_object()
        .str(vm)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    vm.new_exception_msg(error.class().to_owned(), format!("{context}: {message}").into())
}

fn encode_row(vm: &VirtualMachine, table: &TableDef, values: &PyObjectRef) -> PyResult<Vec<u8>> {
    let cells: Vec<PyObjectRef> = values.try_to_value(vm)?;
    if cells.len() != table.columns.len() {
        return Err(vm.new_value_error(format!(
            "table {:?} has {} columns, got a row of {}",
            table.name,
            table.columns.len(),
            cells.len()
        )));
    }
    let mut row = Vec::new();
    for (column, cell) in table.columns.iter().zip(&cells) {
        column.ty.encode(vm, cell, &mut row).map_err(|e| {
            let context = format!("table {:?} column {:?}", table.name, column.name);
            with_context(vm, &e, context)
        })?;
    }
    Ok(row)
}

fn decode_rows(vm: &VirtualMachine, table: &TableDef, mut input: &[u8]) -> PyResult<Vec<PyObjectRef>> {
    let mut rows = Vec::new();
    while !input.is_empty() {
        let mut cells = Vec::with_capacity(table.columns.len());
        for column in &table.columns {
            cells.push(column.ty.decode(vm, &mut input).map_err(|e| {
                let context = format!("table {:?} column {:?}", table.name, column.name);
                with_context(vm, &e, context)
            })?);
        }
        rows.push(vm.ctx.new_tuple(cells).into());
    }
    Ok(rows)
}

fn insert(vm: &VirtualMachine, table_name: &str, values: &PyObjectRef) -> PyResult<()> {
    let (schema, index) = table_def(vm, table_name)?;
    let mut row = encode_row(vm, &schema.tables[index], values)?;
    let id = sys::table_id_from_name(table_name)
        .map_err(|e| vm.new_runtime_error(format!("host has no table {table_name:?}: {e}")))?;
    sys::datastore_insert_bsatn(id, &mut row)
        .map_err(|e| vm.new_runtime_error(format!("insert into table {table_name:?} failed: {e}")))?;
    Ok(())
}

fn scan(vm: &VirtualMachine, table_name: &str) -> PyResult<Vec<PyObjectRef>> {
    let (schema, index) = table_def(vm, table_name)?;
    let id = sys::table_id_from_name(table_name)
        .map_err(|e| vm.new_runtime_error(format!("host has no table {table_name:?}: {e}")))?;
    let mut iter = sys::datastore_table_scan_bsatn(id)
        .map_err(|e| vm.new_runtime_error(format!("scan of table {table_name:?} failed: {e}")))?;
    let mut buf = Vec::new();
    while !iter.is_exhausted() {
        iter.read(&mut buf);
    }
    decode_rows(vm, &schema.tables[index], &buf)
}

fn log(vm: &VirtualMachine, level: u8, message: &str) -> PyResult<()> {
    let level = match level {
        0 => sys::LogLevel::Error,
        1 => sys::LogLevel::Warn,
        2 => sys::LogLevel::Info,
        3 => sys::LogLevel::Debug,
        4 => sys::LogLevel::Trace,
        other => return Err(vm.new_value_error(format!("unknown log level {other}, expected 0 (error) to 4 (trace)"))),
    };
    sys::console_log(level, None, None, None, message);
    Ok(())
}

#[rustpython_vm::pymodule]
pub mod _stdb_host {
    use rustpython_vm::{PyObjectRef, PyResult, VirtualMachine};

    #[pyfunction]
    fn insert(table: String, values: PyObjectRef, vm: &VirtualMachine) -> PyResult<()> {
        super::insert(vm, &table, &values)
    }

    #[pyfunction]
    fn scan(table: String, vm: &VirtualMachine) -> PyResult<PyObjectRef> {
        Ok(vm.ctx.new_list(super::scan(vm, &table)?).into())
    }

    #[pyfunction]
    fn log(level: u8, message: String, vm: &VirtualMachine) -> PyResult<()> {
        super::log(vm, level, &message)
    }

    #[pyfunction]
    fn random_u64() -> u64 {
        super::rng::next_user_u64()
    }
}
