//! The schema Python declares, and the `RawModuleDef` the host reads from it.

use rustpython_vm::{PyObjectRef, PyResult, VirtualMachine};
use spacetimedb_lib::{
    ProductType, RawModuleDef,
    db::raw_def::{
        v9::{RawIndexAlgorithm, TableAccess},
        v10::RawModuleDefV10Builder,
    },
};

use crate::types::Ty;

#[derive(Debug, Clone)]
pub struct Column {
    pub name: String,
    pub ty: Ty,
}

/// A btree index. A unique index is also a unique constraint on its single column.
#[derive(Debug, Clone)]
pub struct IndexDef {
    pub accessor: String,
    pub columns: Vec<usize>,
    pub unique: bool,
}

#[derive(Debug, Clone)]
pub struct TableDef {
    pub name: String,
    pub public: bool,
    pub columns: Vec<Column>,
    pub primary_key: Option<usize>,
    pub auto_inc: Vec<usize>,
    pub indexes: Vec<IndexDef>,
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

fn entry(vm: &VirtualMachine, dict: &PyObjectRef, key: &str) -> PyResult<PyObjectRef> {
    dict.get_item(key, vm)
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

fn column_position(vm: &VirtualMachine, table: &str, columns: &[Column], name: &str) -> PyResult<usize> {
    columns
        .iter()
        .position(|column| column.name == name)
        .ok_or_else(|| vm.new_value_error(format!("table {table:?} has no column {name:?}")))
}

fn positions(vm: &VirtualMachine, table: &str, columns: &[Column], names: &PyObjectRef) -> PyResult<Vec<usize>> {
    items(vm, names)?
        .iter()
        .map(|name| column_position(vm, table, columns, &name.try_to_value::<String>(vm)?))
        .collect()
}

fn indexes(vm: &VirtualMachine, table: &str, columns: &[Column], obj: &PyObjectRef) -> PyResult<Vec<IndexDef>> {
    items(vm, obj)?
        .iter()
        .map(|index| {
            let parts = items(vm, index)?;
            let [accessor, cols, unique] = parts.as_slice() else {
                return Err(vm.new_value_error(format!("index needs (name, columns, unique), got {} items", parts.len())));
            };
            Ok(IndexDef {
                accessor: accessor.try_to_value(vm)?,
                columns: positions(vm, table, columns, cols)?,
                unique: unique.try_to_value(vm)?,
            })
        })
        .collect()
}

fn table(vm: &VirtualMachine, dict: &PyObjectRef) -> PyResult<TableDef> {
    let name: String = entry(vm, dict, "name")?.try_to_value(vm)?;
    let cols = columns(vm, &entry(vm, dict, "columns")?)?;
    let primary_key = entry(vm, dict, "primary_key")?;
    let primary_key = if vm.is_none(&primary_key) {
        None
    } else {
        Some(column_position(vm, &name, &cols, &primary_key.try_to_value::<String>(vm)?)?)
    };
    Ok(TableDef {
        public: entry(vm, dict, "public")?.try_to_value(vm)?,
        auto_inc: positions(vm, &name, &cols, &entry(vm, dict, "auto_inc")?)?,
        indexes: indexes(vm, &name, &cols, &entry(vm, dict, "indexes")?)?,
        primary_key,
        columns: cols,
        name,
    })
}

impl TableDef {
    /// The name the host gives the index, which `index_id_from_name` looks up.
    pub fn index_name(&self, index: &IndexDef) -> String {
        let columns: Vec<&str> = index.columns.iter().map(|&c| self.columns[c].name.as_str()).collect();
        format!("{}_{}_idx_btree", self.name, columns.join("_"))
    }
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
            .map(|dict| table(vm, dict))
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
            let mut def = builder
                .build_table_with_new_type(table.name.clone(), product_type(&table.columns), true)
                .with_access(access);
            for index in &table.indexes {
                if index.unique {
                    def = def.with_unique_constraint(index.columns[0] as u16);
                }
                let algorithm = RawIndexAlgorithm::BTree {
                    columns: index.columns.iter().map(|&c| c as u16).collect(),
                };
                def = def.with_index(algorithm, table.index_name(index), index.accessor.clone());
            }
            if let Some(primary_key) = table.primary_key {
                def = def.with_primary_key(primary_key as u16);
            }
            for &column in &table.auto_inc {
                def = def.with_column_sequence(column as u16);
            }
            def.finish();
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
