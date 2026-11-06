//! The native `_stdb_host` module: the only way Python code reaches the SpacetimeDB host.
//!
//! Rows cross this boundary as plain tuples in column order. Encoding to BSATN happens here.

use std::{cell::RefCell, rc::Rc};

use rustpython_vm::{AsObject, PyObjectRef, PyResult, VirtualMachine, builtins::PyBaseExceptionRef};
use spacetimedb_bindings_sys as sys;

use crate::{
    rng,
    schema::{IndexDef, Schema, TableDef},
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

// The host id types are private to `spacetimedb-bindings-sys`, so these are macros to let the types be inferred.
macro_rules! table_id {
    ($vm:expr, $name:expr) => {
        sys::table_id_from_name($name).map_err(|e| $vm.new_runtime_error(format!("host has no table {:?}: {e}", $name)))?
    };
}

/// Evaluates to `(index id, position of the index in the table definition)`.
macro_rules! index_id {
    ($vm:expr, $table:expr, $accessor:expr) => {{
        let position = $table
            .indexes
            .iter()
            .position(|index| index.accessor == $accessor)
            .ok_or_else(|| {
                $vm.new_key_error(
                    $vm.ctx
                        .new_str(format!("table {:?} has no index {:?}", $table.name, $accessor))
                        .into(),
                )
            })?;
        let name = $table.index_name(&$table.indexes[position]);
        let id =
            sys::index_id_from_name(&name).map_err(|e| $vm.new_runtime_error(format!("host has no index {name:?}: {e}")))?;
        (id, position)
    }};
}

/// The BSATN of a key: the indexed columns, in index order, one after the other.
fn encode_key(vm: &VirtualMachine, table: &TableDef, index: &IndexDef, key: &PyObjectRef) -> PyResult<Vec<u8>> {
    let cells: Vec<PyObjectRef> = key.try_to_value(vm)?;
    if cells.len() != index.columns.len() {
        return Err(vm.new_value_error(format!(
            "index {:?} of table {:?} has {} columns, got a key of {}",
            index.accessor,
            table.name,
            index.columns.len(),
            cells.len()
        )));
    }
    let mut out = Vec::new();
    for (&column, cell) in index.columns.iter().zip(&cells) {
        let column = &table.columns[column];
        column.ty.encode(vm, cell, &mut out).map_err(|e| {
            let context = format!("table {:?} index {:?} column {:?}", table.name, index.accessor, column.name);
            with_context(vm, &e, context)
        })?;
    }
    Ok(out)
}

/// The host writes back only the generated columns (auto_inc), in column order. Put them into the row we sent.
fn with_generated(vm: &VirtualMachine, table: &TableDef, values: &PyObjectRef, generated: &[u8]) -> PyResult<PyObjectRef> {
    let mut cells: Vec<PyObjectRef> = values.try_to_value(vm)?;
    let mut input = generated;
    let mut columns = table.auto_inc.clone();
    columns.sort_unstable();
    for column in columns {
        cells[column] = table.columns[column].ty.decode(vm, &mut input).map_err(|e| {
            let context = format!("table {:?} generated column {:?}", table.name, table.columns[column].name);
            with_context(vm, &e, context)
        })?;
    }
    Ok(vm.ctx.new_tuple(cells).into())
}

fn insert(vm: &VirtualMachine, table_name: &str, values: &PyObjectRef) -> PyResult<PyObjectRef> {
    let (schema, index) = table_def(vm, table_name)?;
    let table = &schema.tables[index];
    let mut row = encode_row(vm, table, values)?;
    let stored = sys::datastore_insert_bsatn(table_id!(vm, table_name), &mut row)
        .map_err(|e| vm.new_runtime_error(format!("insert into table {table_name:?} failed: {e}")))?;
    with_generated(vm, table, values, stored)
}

fn scan(vm: &VirtualMachine, table_name: &str) -> PyResult<Vec<PyObjectRef>> {
    let (schema, index) = table_def(vm, table_name)?;
    let mut iter = sys::datastore_table_scan_bsatn(table_id!(vm, table_name))
        .map_err(|e| vm.new_runtime_error(format!("scan of table {table_name:?} failed: {e}")))?;
    let mut buf = Vec::new();
    while !iter.is_exhausted() {
        iter.read(&mut buf);
    }
    decode_rows(vm, &schema.tables[index], &buf)
}

fn count(vm: &VirtualMachine, table_name: &str) -> PyResult<u64> {
    table_def(vm, table_name)?;
    sys::datastore_table_row_count(table_id!(vm, table_name))
        .map_err(|e| vm.new_runtime_error(format!("count of table {table_name:?} failed: {e}")))
}

fn find(vm: &VirtualMachine, table_name: &str, accessor: &str, key: &PyObjectRef) -> PyResult<Vec<PyObjectRef>> {
    let (schema, table_index) = table_def(vm, table_name)?;
    let table = &schema.tables[table_index];
    let (id, position) = index_id!(vm, table, accessor);
    let point = encode_key(vm, table, &table.indexes[position], key)?;
    let mut iter = sys::datastore_index_scan_point_bsatn(id, &point)
        .map_err(|e| vm.new_runtime_error(format!("lookup in index {accessor:?} of table {table_name:?} failed: {e}")))?;
    let mut buf = Vec::new();
    while !iter.is_exhausted() {
        iter.read(&mut buf);
    }
    decode_rows(vm, table, &buf)
}

fn delete_by_index(vm: &VirtualMachine, table_name: &str, accessor: &str, key: &PyObjectRef) -> PyResult<u32> {
    let (schema, table_index) = table_def(vm, table_name)?;
    let table = &schema.tables[table_index];
    let (id, position) = index_id!(vm, table, accessor);
    let point = encode_key(vm, table, &table.indexes[position], key)?;
    sys::datastore_delete_by_index_scan_point_bsatn(id, &point)
        .map_err(|e| vm.new_runtime_error(format!("delete in index {accessor:?} of table {table_name:?} failed: {e}")))
}

fn update(vm: &VirtualMachine, table_name: &str, accessor: &str, values: &PyObjectRef) -> PyResult<PyObjectRef> {
    let (schema, table_index) = table_def(vm, table_name)?;
    let table = &schema.tables[table_index];
    let (id, position) = index_id!(vm, table, accessor);
    if !table.indexes[position].unique {
        return Err(vm.new_value_error(format!(
            "index {accessor:?} of table {table_name:?} is not unique, update needs a unique index"
        )));
    }
    let mut row = encode_row(vm, table, values)?;
    sys::datastore_update_bsatn(table_id!(vm, table_name), id, &mut row)
        .map_err(|e| vm.new_runtime_error(format!("update in index {accessor:?} of table {table_name:?} failed: {e}")))?;
    // Nothing is generated on update, the stored row is the one we sent.
    Ok(values.clone())
}

fn delete_row(vm: &VirtualMachine, table_name: &str, values: &PyObjectRef) -> PyResult<u32> {
    let (schema, index) = table_def(vm, table_name)?;
    let row = encode_row(vm, &schema.tables[index], values)?;
    // The host reads a list of rows: a length, then the rows.
    let mut relation = 1u32.to_le_bytes().to_vec();
    relation.extend(row);
    sys::datastore_delete_all_by_eq_bsatn(table_id!(vm, table_name), &relation)
        .map_err(|e| vm.new_runtime_error(format!("delete from table {table_name:?} failed: {e}")))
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
    fn insert(table: String, values: PyObjectRef, vm: &VirtualMachine) -> PyResult<PyObjectRef> {
        super::insert(vm, &table, &values)
    }

    #[pyfunction]
    fn scan(table: String, vm: &VirtualMachine) -> PyResult<PyObjectRef> {
        Ok(vm.ctx.new_list(super::scan(vm, &table)?).into())
    }

    #[pyfunction]
    fn count(table: String, vm: &VirtualMachine) -> PyResult<u64> {
        super::count(vm, &table)
    }

    #[pyfunction]
    fn find(table: String, index: String, key: PyObjectRef, vm: &VirtualMachine) -> PyResult<PyObjectRef> {
        Ok(vm.ctx.new_list(super::find(vm, &table, &index, &key)?).into())
    }

    #[pyfunction]
    fn update(table: String, index: String, values: PyObjectRef, vm: &VirtualMachine) -> PyResult<PyObjectRef> {
        super::update(vm, &table, &index, &values)
    }

    #[pyfunction]
    fn delete_by_index(table: String, index: String, key: PyObjectRef, vm: &VirtualMachine) -> PyResult<u32> {
        super::delete_by_index(vm, &table, &index, &key)
    }

    #[pyfunction]
    fn delete_row(table: String, values: PyObjectRef, vm: &VirtualMachine) -> PyResult<u32> {
        super::delete_row(vm, &table, &values)
    }

    #[pyfunction]
    fn log(level: u8, message: String, vm: &VirtualMachine) -> PyResult<()> {
        super::log(vm, level, &message)
    }

    #[pyfunction]
    fn module_identity(vm: &VirtualMachine) -> PyObjectRef {
        vm.ctx.new_bytes(super::sys::identity().to_vec()).into()
    }

    #[pyfunction]
    fn random_u64() -> u64 {
        super::rng::next_user_u64()
    }
}
