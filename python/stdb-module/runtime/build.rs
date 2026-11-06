//! Prepares the Python files that are frozen into the wasm.
//!
//! The Python files are frozen into the wasm by a macro, which cargo does not know reads them, so this script
//! tells cargo to watch them. It also copies the modules in `stdlib-modules.txt` out of RustPython's `Lib`
//! into the build directory, and writes the macro call that freezes them. Only listed modules are frozen: the
//! rest of the standard library needs an OS or a clock, and makes the module much bigger.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn module_file(lib: &Path, module: &str) -> Option<std::path::PathBuf> {
    let base = module.split('.').fold(lib.to_path_buf(), |path, part| path.join(part));
    let package = base.join("__init__.py");
    if package.exists() {
        return Some(package);
    }
    Some(base.with_extension("py")).filter(|path| path.exists())
}

/// Copies the `.py` files of a directory tree, keeping the layout.
fn copy_python_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create a staging directory");
    for entry in fs::read_dir(from).unwrap_or_else(|e| panic!("read {}: {e}", from.display())) {
        let path = entry.expect("read a directory entry").path();
        let target = to.join(path.file_name().expect("an entry has a name"));
        if path.is_dir() {
            copy_python_tree(&path, &target);
        } else if path.extension().is_some_and(|extension| extension == "py") {
            fs::copy(&path, &target).unwrap_or_else(|e| panic!("copy {}: {e}", path.display()));
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=user");
    println!("cargo:rerun-if-changed=../src");
    println!("cargo:rerun-if-changed=stdlib-modules.txt");

    let lib = Path::new(rustpython_pylib::LIB_PATH);
    let out = Path::new(&env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("stdlib");
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out).expect("create the stdlib staging directory");

    let list = fs::read_to_string("stdlib-modules.txt").expect("read stdlib-modules.txt");
    for module in list.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let source = module_file(lib, module).unwrap_or_else(|| panic!("stdlib module {module:?} is not in {}", lib.display()));
        let relative = module.split('.').collect::<Vec<_>>().join("/");
        let target = if source.ends_with("__init__.py") {
            out.join(&relative).join("__init__.py")
        } else {
            out.join(format!("{relative}.py"))
        };
        fs::create_dir_all(target.parent().expect("a file has a parent")).expect("create a module directory");
        fs::copy(&source, &target).unwrap_or_else(|e| panic!("copy {}: {e}", source.display()));
    }

    // Only the `stdb_module` package is frozen, not the other packages that sit next to it in `../src`
    // (the command line tool), which a module never needs.
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let package_root = out_dir.join("stdb_module_root");
    let _ = fs::remove_dir_all(&package_root);
    copy_python_tree(Path::new("../src/stdb_module"), &package_root.join("stdb_module"));

    // `py_freeze!` only takes a string literal, so the path of each staging directory is written into the call.
    let freeze = |name: &str, dir: &Path| {
        format!(
            "pub static {name}: &rustpython_vm::frozen::FrozenLib = rustpython_vm::py_freeze!(dir = {:?});\n",
            dir.display().to_string()
        )
    };
    let calls = freeze("FROZEN_STDLIB", &out) + &freeze("STDB_MODULE", &package_root);
    fs::write(out_dir.join("frozen.rs"), calls).expect("write frozen.rs");
}
