//! The Python files are frozen into the wasm by a macro, which cargo does not know reads them.
//! Without this, editing a `.py` file would not rebuild the module.

fn main() {
    println!("cargo:rerun-if-changed=user");
    println!("cargo:rerun-if-changed=../src");
}
