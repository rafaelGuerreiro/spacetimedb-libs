//! Runs a Python SpacetimeDB module inside wasm.
//!
//! The host talks to a module through a fixed ABI: `__describe_module__` once, then `__call_reducer__`
//! per call. This crate exports both, and answers them by running Python on RustPython:
//!
//! - describe: import the module's `main`, collect what its decorators registered, and turn that into the
//!   module definition the host expects.
//! - call: decode the arguments, run the Python reducer, map a Python exception to a reducer error.
//!
//! Python reaches the host only through the native `_stdb_host` module (see `host.rs`). The interpreter has
//! no standard library, no clock and no OS randomness, so reducers stay deterministic.

mod host;
mod rng;
mod schema;
mod types;

use std::{cell::RefCell, rc::Rc};

use rustpython_vm::{AsObject, Interpreter, PyObjectRef, PyResult, Settings, VirtualMachine, frozen::FrozenLib};
use spacetimedb_bindings_sys as sys;
use spacetimedb_lib::{AlgebraicType, ProductType, RawModuleDef, db::raw_def::v10::RawModuleDefV10Builder};
use sys::raw::{BytesSink, BytesSource};

use crate::schema::Schema;

include!(concat!(env!("OUT_DIR"), "/frozen.rs"));
/// The module's own Python files, staged by `scripts/build-wasm.sh`. The entry point is `main`.
static USER_MODULES: &FrozenLib = rustpython_vm::py_freeze!(dir = "../user");

/// Returned by `__call_reducer__` after the message was written to the error sink.
const HOST_CALL_FAILURE: i16 = 1;
const NO_SPACE: u16 = 8;
const NO_SUCH_BYTES: u16 = 3;

thread_local! {
    static INTERPRETER: RefCell<Option<Rc<Interpreter>>> = const { RefCell::new(None) };
}

/// Native modules that RustPython always has, but that need an OS or a clock. A reducer must be deterministic and
/// the host has neither, so importing them raises `ImportError` instead of trapping later (`time.time()` would).
const BLOCKED_NATIVE_MODULES: &[&str] = &[
    "time",
    "_signal",
    "pwd",
    "_ctypes",
    "_interpreters",
    "_interpchannels",
    "_interpqueues",
];

fn build_interpreter() -> Interpreter {
    let builder = Interpreter::builder(Settings::default());
    let host_module = host::_stdb_host::module_def(&builder.ctx);
    let interpreter = builder
        .add_native_module(host_module)
        .add_frozen_modules(
            STDB_MODULE
                .decode()
                .chain(USER_MODULES.decode())
                .chain(FROZEN_STDLIB.decode()),
        )
        .build();
    interpreter.enter(|vm| {
        let sys_modules = vm.sys_module.get_attr("modules", vm).expect("sys.modules exists");
        for name in BLOCKED_NATIVE_MODULES {
            sys_modules
                .set_item(*name, vm.ctx.none(), vm)
                .unwrap_or_else(|_| panic!("could not block the module {name:?}"));
        }
        // Without this `print()` goes nowhere, since there is no stdout in the host.
        let redirect = || -> PyResult<()> {
            vm.import("stdb_module", 0)?
                .get_attr("_log", vm)?
                .get_attr("redirect_streams", vm)?
                .call((), vm)?;
            Ok(())
        };
        redirect().unwrap_or_else(|e| panic!("could not redirect stdout: {}", describe_error(vm, &e)));
    });
    interpreter
}

fn interpreter() -> Rc<Interpreter> {
    INTERPRETER.with_borrow_mut(|slot| slot.get_or_insert_with(|| Rc::new(build_interpreter())).clone())
}

fn describe_error(vm: &VirtualMachine, error: &rustpython_vm::builtins::PyBaseExceptionRef) -> String {
    let message = error
        .as_object()
        .str(vm)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{}: {message}", error.class().name())
}

/// `import a.b` hands back `a`, so reach the submodule through the package.
fn registry(vm: &VirtualMachine) -> PyResult<PyObjectRef> {
    vm.import("stdb_module", 0)?.get_attr("_registry", vm)
}

fn load_schema(vm: &VirtualMachine) -> PyResult<Rc<Schema>> {
    vm.import("main", 0)?;
    let described = registry(vm)?.get_attr("describe", vm)?.call((), vm)?;
    Ok(Rc::new(Schema::from_python(vm, &described)?))
}

fn ensure_schema() -> Result<Rc<Schema>, String> {
    if let Some(schema) = host::schema() {
        return Ok(schema);
    }
    let schema = interpreter()
        .enter(|vm| load_schema(vm).map_err(|e| format!("could not load the Python module: {}", describe_error(vm, &e))))?;
    host::set_schema(schema.clone());
    Ok(schema)
}

fn write_to_sink(sink: BytesSink, mut buf: &[u8]) {
    while !buf.is_empty() {
        let mut len = buf.len();
        // SAFETY: `buf` is valid for `len` bytes and the host owns `sink`.
        match unsafe { sys::raw::bytes_sink_write(sink, buf.as_ptr(), &mut len) } {
            0 => buf = &buf[len..],
            NO_SUCH_BYTES => panic!("host passed an invalid sink"),
            NO_SPACE => panic!("no space left in the host sink"),
            other => panic!("unexpected error {other} from bytes_sink_write"),
        }
    }
}

fn read_source(source: BytesSource) -> Vec<u8> {
    let mut buf = Vec::new();
    if source == BytesSource::INVALID {
        return buf;
    }
    loop {
        buf.reserve(1024);
        let spare = buf.spare_capacity_mut();
        let mut len = spare.len();
        // SAFETY: the host writes at most `len` bytes into the spare capacity, and we only count what it wrote.
        let ret = unsafe { sys::raw::bytes_source_read(source, spare.as_mut_ptr().cast(), &mut len) };
        if ret <= 0 {
            // SAFETY: the host initialised `len` bytes.
            unsafe { buf.set_len(buf.len() + len) };
        }
        match ret {
            -1 => return buf,
            0 => {},
            other => panic!("unexpected error {other} from bytes_source_read"),
        }
    }
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        sys::console_log(sys::LogLevel::Panic, None, None, None, &info.to_string())
    }));
}

/// A module definition that is invalid on purpose, to carry a Python load error to the person publishing.
///
/// A panic here only shows up as a bare wasm trap, and `console_log` is not shown while publishing. The host
/// validates the definition and prints the offending name in full, so the message travels as a reducer name.
fn load_error_module_def(message: &str) -> RawModuleDef {
    let mut builder = RawModuleDefV10Builder::new();
    builder.add_reducer(
        message.to_owned(),
        ProductType::from_iter(std::iter::empty::<(String, AlgebraicType)>()),
    );
    RawModuleDef::V10(builder.finish())
}

/// Called once by the host to learn the tables and reducers.
#[unsafe(no_mangle)]
extern "C" fn __describe_module__(description: BytesSink) {
    install_panic_hook();
    let module_def = match ensure_schema() {
        Ok(schema) => schema.module_def(),
        Err(message) => load_error_module_def(&message),
    };
    let bytes =
        spacetimedb_lib::bsatn::to_vec(&module_def).unwrap_or_else(|e| panic!("could not encode the module definition: {e}"));
    write_to_sink(description, &bytes);
}

fn reconstruct_sender(parts: [u64; 4]) -> Vec<u8> {
    parts.iter().flat_map(|part| part.to_le_bytes()).collect()
}

/// `None` for the all-zero id, which the host sends when there is no connection.
fn reconstruct_connection_id(parts: [u64; 2]) -> Option<Vec<u8>> {
    if parts == [0, 0] {
        return None;
    }
    Some(parts.iter().flat_map(|part| part.to_le_bytes()).collect())
}

struct CallInfo {
    id: usize,
    sender: Vec<u8>,
    connection_id: Option<Vec<u8>>,
    timestamp_micros: u64,
}

fn run_reducer(schema: &Schema, call: CallInfo, args: &[u8]) -> Result<(), String> {
    let reducer = schema
        .reducers
        .get(call.id)
        .ok_or_else(|| format!("no reducer with id {}", call.id))?;
    rng::reseed(call.timestamp_micros);
    interpreter().enter(|vm| {
        let run = || -> PyResult<()> {
            let mut input = args;
            let mut values = Vec::with_capacity(reducer.params.len());
            for param in &reducer.params {
                values.push(param.ty.decode(vm, &mut input)?);
            }
            let connection_id = call
                .connection_id
                .map_or_else(|| vm.ctx.none(), |id| vm.ctx.new_bytes(id).into());
            registry(vm)?.get_attr("call_reducer", vm)?.call(
                (
                    call.id,
                    vm.ctx.new_bytes(call.sender),
                    connection_id,
                    call.timestamp_micros,
                    vm.ctx.new_tuple(values),
                ),
                vm,
            )?;
            Ok(())
        };
        run().map_err(|e| format!("reducer {:?} failed: {}", reducer.name, describe_error(vm, &e)))
    })
}

/// The `Row` type of a view's `Array(Row)` or `Option(Row)` return type.
fn view_row(view: &schema::ViewDef) -> &types::Ty {
    match &view.returns {
        types::Ty::Array(row) | types::Ty::Option(row) => row,
        other => unreachable!("a view returns an array or option of rows, got {other:?}"),
    }
}

/// Runs a view and returns the bytes the host expects: a `RowData` header, then the rows as an array.
fn run_view(schema: &Schema, anonymous: bool, id: usize, sender: Option<Vec<u8>>, args: &[u8]) -> Result<Vec<u8>, String> {
    let view = schema
        .views
        .iter()
        .filter(|view| view.anonymous == anonymous)
        .nth(id)
        .ok_or_else(|| {
            format!(
                "no {} view with id {id}",
                if anonymous { "anonymous" } else { "caller-specific" }
            )
        })?;
    interpreter().enter(|vm| {
        let run = || -> PyResult<Vec<u8>> {
            let mut input = args;
            let mut values = Vec::with_capacity(view.params.len());
            for param in &view.params {
                values.push(param.ty.decode(vm, &mut input)?);
            }
            let sender = sender.map_or_else(|| vm.ctx.none(), |sender| vm.ctx.new_bytes(sender).into());
            let rows = registry(vm)?
                .get_attr("call_view", vm)?
                .call((id, anonymous, sender, vm.ctx.new_tuple(values)), vm)?;
            // The header is the first variant, `RowData`. An option view is sent as an array of zero or one rows.
            let mut out = vec![0];
            types::Ty::Array(Box::new(view_row(view).clone())).encode(vm, &rows, &mut out)?;
            Ok(out)
        };
        run().map_err(|e| format!("view {:?} failed: {}", view.name, describe_error(vm, &e)))
    })
}

/// The view result format is identified by this return code.
const VIEW_RESULT_WITH_HEADER: i16 = 2;

/// Called by the host to run a view for a caller.
#[unsafe(no_mangle)]
extern "C" fn __call_view__(
    id: usize,
    sender_0: u64,
    sender_1: u64,
    sender_2: u64,
    sender_3: u64,
    args: BytesSource,
    sink: BytesSink,
) -> i16 {
    install_panic_hook();
    let sender = reconstruct_sender([sender_0, sender_1, sender_2, sender_3]);
    let bytes = ensure_schema()
        .and_then(|schema| run_view(&schema, false, id, Some(sender), &read_source(args)))
        .unwrap_or_else(|message| panic!("{message}"));
    write_to_sink(sink, &bytes);
    VIEW_RESULT_WITH_HEADER
}

/// Called by the host to run a view that does not depend on the caller.
#[unsafe(no_mangle)]
extern "C" fn __call_view_anon__(id: usize, args: BytesSource, sink: BytesSink) -> i16 {
    install_panic_hook();
    let bytes = ensure_schema()
        .and_then(|schema| run_view(&schema, true, id, None, &read_source(args)))
        .unwrap_or_else(|message| panic!("{message}"));
    write_to_sink(sink, &bytes);
    VIEW_RESULT_WITH_HEADER
}

/// Called by the host for every reducer call.
#[unsafe(no_mangle)]
extern "C" fn __call_reducer__(
    id: usize,
    sender_0: u64,
    sender_1: u64,
    sender_2: u64,
    sender_3: u64,
    conn_id_0: u64,
    conn_id_1: u64,
    timestamp: u64,
    args: BytesSource,
    error: BytesSink,
) -> i16 {
    install_panic_hook();
    let call = CallInfo {
        id,
        sender: reconstruct_sender([sender_0, sender_1, sender_2, sender_3]),
        connection_id: reconstruct_connection_id([conn_id_0, conn_id_1]),
        timestamp_micros: timestamp,
    };
    let result = ensure_schema().and_then(|schema| run_reducer(&schema, call, &read_source(args)));
    match result {
        Ok(()) => 0,
        Err(message) => {
            write_to_sink(error, message.as_bytes());
            HOST_CALL_FAILURE
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECLARATIONS: &str = r#"
from stdb_module import AnonymousViewContext, ReducerContext, ViewContext, column, index, reducer, table, u32, u64, view, _registry

@table(name="player", public=True)
class Player:
    id: u32
    name: str
    nickname: str | None
    tags: list[str]

@table(name="item", indexes=[index("owner", "kind", name="by_owner_kind")])
class Item:
    id: u64 = column(primary_key=True, auto_inc=True)
    sku: str = column(unique=True)
    owner: u32 = column(index=True)
    kind: str

@reducer
def add_player(ctx: ReducerContext, id: u32, name: str) -> None:
    pass

@view
def my_items(ctx: ViewContext) -> list[Item]:
    return []

@view(anonymous=True)
def top_items(ctx: AnonymousViewContext, owner: u32) -> list[Item]:
    return []

@view
def first_item(ctx: ViewContext) -> Item | None:
    return None

_registry.describe()
"#;

    fn run_python(source: &str) -> Result<Rc<Schema>, String> {
        let interp = build_interpreter();
        interp.enter(|vm| {
            let run = || -> PyResult<Rc<Schema>> {
                let scope = vm.new_scope_with_builtins();
                let described = vm.run_block_expr(scope, source)?;
                Ok(Rc::new(Schema::from_python(vm, &described)?))
            };
            run().map_err(|e| describe_error(vm, &e))
        })
    }

    fn eval_python(source: &str) -> Result<String, String> {
        let interp = build_interpreter();
        interp.enter(|vm| {
            let run = || -> PyResult<String> {
                let result = vm.run_block_expr(vm.new_scope_with_builtins(), source)?;
                Ok(result.repr(vm)?.to_string_lossy().into_owned())
            };
            run().map_err(|e| describe_error(vm, &e))
        })
    }

    #[test]
    fn every_frozen_stdlib_module_imports() {
        let failures: Vec<String> = include_str!("../stdlib-modules.txt")
            .lines()
            .filter(|module| !module.is_empty())
            .filter_map(|module| {
                eval_python(&format!("import {module}\n0"))
                    .err()
                    .map(|e| format!("{module}: {e}"))
            })
            .collect();

        assert!(failures.is_empty(), "modules that fail to import:\n{}", failures.join("\n"));
    }

    #[test]
    fn the_standard_library_works_for_reducer_style_code() {
        let source = r#"
import json, re, enum, typing, functools, collections, copy, textwrap, bisect, heapq, string
class Color(enum.Enum):
    RED = 1
    GREEN = 2
counts = collections.Counter("abracadabra")
heap = [5, 1, 4]
heapq.heapify(heap)
(json.dumps({"a": [1, 2, {"b": None}]}, sort_keys=True),
 json.loads('{"x": [1, 2.5, "y"]}'),
 re.sub(r"(\d+)", lambda m: str(int(m.group(1)) * 2), "a1b22"),
 Color(2).name,
 functools.reduce(lambda a, b: a + b, [1, 2, 3]),
 counts.most_common(1),
 copy.deepcopy({"k": [1]}),
 bisect.bisect([1, 3, 5], 4),
 heapq.heappop(heap),
 textwrap.dedent("  hi"),
 typing.Optional[int] is not None)
"#;

        assert_eq!(
            eval_python(source).unwrap(),
            "('{\"a\": [1, 2, {\"b\": null}]}', {'x': [1, 2.5, 'y']}, 'a2b44', 'GREEN', 6, [('a', 5)], {'k': [1]}, 2, 1, 'hi', True)"
        );
    }

    #[test]
    fn modules_that_need_an_os_or_a_clock_cannot_be_imported() {
        for module in ["os", "time", "random", "datetime", "threading", "socket", "pwd", "_signal"] {
            let result = eval_python(&format!("import {module}\n0"));
            assert!(result.is_err(), "{module} can be imported");
        }
    }

    #[test]
    fn python_declarations_become_a_schema() {
        let schema = run_python(DECLARATIONS).unwrap();

        assert_eq!(schema.tables.len(), 2);
        assert_eq!(schema.tables[0].name, "player");
        assert!(schema.tables[0].public);
        assert_eq!(schema.tables[0].columns.len(), 4);
        assert_eq!(schema.reducers[0].name, "add_player");
        assert_eq!(schema.reducers[0].params.len(), 2);
    }

    #[test]
    fn keys_and_indexes_are_read_with_the_names_the_host_gives_them() {
        let schema = run_python(DECLARATIONS).unwrap();
        let item = &schema.tables[1];

        assert_eq!(item.primary_key, Some(0));
        assert_eq!(item.auto_inc, vec![0]);
        let names: Vec<String> = item.indexes.iter().map(|index| item.index_name(index)).collect();
        assert_eq!(
            names,
            [
                "item_id_idx_btree",
                "item_sku_idx_btree",
                "item_owner_idx_btree",
                "item_owner_kind_idx_btree"
            ]
        );
        let unique: Vec<bool> = item.indexes.iter().map(|index| index.unique).collect();
        assert_eq!(unique, [true, true, false, false]);
    }

    #[test]
    fn views_are_read_with_their_kind_and_index() {
        let schema = run_python(DECLARATIONS).unwrap();

        let views: Vec<(&str, bool, usize)> = schema.views.iter().map(|v| (v.name.as_str(), v.anonymous, v.index)).collect();
        assert_eq!(
            views,
            [("my_items", false, 0), ("top_items", true, 0), ("first_item", false, 1)]
        );
        assert_eq!(schema.views[1].params.len(), 1);
        assert!(matches!(schema.views[2].returns, types::Ty::Option(_)));
    }

    #[test]
    fn schema_encodes_to_a_module_definition() {
        let schema = run_python(DECLARATIONS).unwrap();

        let bytes = spacetimedb_lib::bsatn::to_vec(&schema.module_def()).unwrap();

        assert!(!bytes.is_empty());
    }

    #[test]
    fn sender_is_four_little_endian_u64_parts_lowest_bytes_first() {
        let sender = reconstruct_sender([0x0807060504030201, 0x100F0E0D0C0B0A09, 0x1817161514131211, 0x201F1E1D1C1B1A19]);
        assert_eq!(sender, (1..=32).collect::<Vec<u8>>());
    }

    #[test]
    fn all_zero_connection_id_means_no_connection() {
        assert_eq!(reconstruct_connection_id([0, 0]), None);
    }

    #[test]
    fn connection_id_is_two_little_endian_u64_parts() {
        let id = reconstruct_connection_id([0x0807060504030201, 0x100F0E0D0C0B0A09]);
        assert_eq!(id, Some((1..=16).collect::<Vec<u8>>()));
    }
}
