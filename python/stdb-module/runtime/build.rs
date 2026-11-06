//! Prepares the frozen standard library.
//!
//! The Python files are frozen into the wasm by a macro, which cargo does not know reads them, so this script
//! tells cargo to watch them. It also copies the modules in `stdlib-modules.txt` out of RustPython's `Lib`
//! into the build directory, and writes the macro call that freezes them. Only listed modules are frozen: the
//! rest of the standard library needs an OS or a clock, and makes the module much bigger.

use std::{env, fs, path::Path};

fn module_file(lib: &Path, module: &str) -> Option<std::path::PathBuf> {
    let base = module.split('.').fold(lib.to_path_buf(), |path, part| path.join(part));
    let package = base.join("__init__.py");
    if package.exists() {
        return Some(package);
    }
    Some(base.with_extension("py")).filter(|path| path.exists())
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

    // `py_freeze!` only takes a string literal, so the path of the staging directory is written into the call.
    let call = format!(
        "pub static FROZEN_STDLIB: &rustpython_vm::frozen::FrozenLib = rustpython_vm::py_freeze!(dir = {:?});\n",
        out.display().to_string()
    );
    fs::write(
        Path::new(&env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("frozen_stdlib.rs"),
        call,
    )
    .expect("write frozen_stdlib.rs");
}
