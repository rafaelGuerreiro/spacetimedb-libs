//! The schema Python declares, and the `RawModuleDef` the host reads from it.

use rustpython_vm::{PyObjectRef, PyResult, VirtualMachine};
use spacetimedb_lib::{
    ProductType, RawModuleDef,
    db::raw_def::{v9::TableAccess, v10::RawModuleDefV10Builder},
};

use crate::types::Ty;

#[derive(Debug, Clone)]
pub struct Column {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug, Clone)]
pub struct TableDef {
    pub name: String,
    pub public: bool,
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone)]
pub struct ReducerDef {
    pub name: String,
    pub params: Vec<Column>,
}

#[derive(Debug, Clone, Default)]
pub struct Schema {
    pub tables: Vec<TableDef>,
    pub reducers: Vec<ReducerDef>,
}

fn items(vm: &VirtualMachine, obj: &PyObjectRef) -> PyResult<Vec<PyObjectRef>> {
    obj.try_to_value(vm)
}

fn columns(vm: &VirtualMachine, obj: &PyObjectRef) -> PyResult<Vec<Column>> {
    items(vm, obj)?
        .iter()
        .map(|pair| {
            let parts = items(vm, pair)?;
            match parts.as_slice() {
                [name, desc] => Ok(Column {
                    name: name.try_to_value(vm)?,
                    ty: Ty::parse(vm, desc)?,
                }),
                other => Err(vm.new_value_error(format!("column needs (name, type), got {} items", other.len()))),
            }
        })
        .collect()
}

impl Schema {
    /// Reads `(tables, reducers)` as returned by `stdb_module._registry.describe()`.
    pub fn from_python(vm: &VirtualMachine, described: &PyObjectRef) -> PyResult<Schema> {
        let parts = items(vm, described)?;
        let [tables, reducers] = parts.as_slice() else {
            return Err(vm.new_value_error("describe() must return (tables, reducers)"));
        };
        let tables = items(vm, tables)?
            .iter()
            .map(|table| {
                let parts = items(vm, table)?;
                match parts.as_slice() {
                    [name, public, cols] => Ok(TableDef {
                        name: name.try_to_value(vm)?,
                        public: public.try_to_value(vm)?,
                        columns: columns(vm, cols)?,
                    }),
                    other => Err(vm.new_value_error(format!("table needs (name, public, columns), got {} items", other.len()))),
                }
            })
            .collect::<PyResult<_>>()?;
        let reducers = items(vm, reducers)?
            .iter()
            .map(|reducer| {
                let parts = items(vm, reducer)?;
                match parts.as_slice() {
                    [name, params] => Ok(ReducerDef {
                        name: name.try_to_value(vm)?,
                        params: columns(vm, params)?,
                    }),
                    other => Err(vm.new_value_error(format!("reducer needs (name, params), got {} items", other.len()))),
                }
            })
            .collect::<PyResult<_>>()?;
        Ok(Schema { tables, reducers })
    }

    pub fn module_def(&self) -> RawModuleDef {
        let mut builder = RawModuleDefV10Builder::new();
        for table in &self.tables {
            let access = if table.public {
                TableAccess::Public
            } else {
                TableAccess::Private
            };
            // Custom ordering keeps the columns in the order the Python class declares them.
            builder
                .build_table_with_new_type(table.name.clone(), product_type(&table.columns), true)
                .with_access(access)
                .finish();
        }
        for reducer in &self.reducers {
            builder.add_reducer(reducer.name.clone(), product_type(&reducer.params));
        }
        RawModuleDef::V10(builder.finish())
    }
}

fn product_type(columns: &[Column]) -> ProductType {
    columns
        .iter()
        .map(|column| (column.name.clone(), column.ty.algebraic()))
        .collect()
}
