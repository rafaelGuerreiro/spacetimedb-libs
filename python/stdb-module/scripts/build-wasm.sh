#!/usr/bin/env bash
# Builds a Python SpacetimeDB module into a wasm file.
#
# usage: scripts/build-wasm.sh <module-dir> <out.wasm>
#
# <module-dir> holds the module's .py files. `main.py` is the entry point and must import everything else.
set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "usage: $0 <module-dir> <out.wasm>" >&2
    exit 2
fi

module_dir="$(cd "$1" && pwd)"
out="$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"
runtime="$(cd "$(dirname "$0")/../runtime" && pwd)"

if [ ! -f "$module_dir/main.py" ]; then
    echo "error: $module_dir/main.py not found, it is the module's entry point" >&2
    exit 1
fi

# The runtime freezes whatever is in user/ at build time.
find "$runtime/user" -mindepth 1 ! -name .gitkeep -delete
(cd "$module_dir" && find . -name '*.py' -print0 | cpio -0pdm --quiet "$runtime/user")

(cd "$runtime" && cargo build --release --target wasm32-unknown-unknown)
wasm="$runtime/target/wasm32-unknown-unknown/release/stdb_py_runtime.wasm"

# Only features the SpacetimeDB host accepts. `--all-features` produces a module the host rejects.
if command -v wasm-opt >/dev/null; then
    wasm-opt -Oz --enable-bulk-memory --enable-sign-ext --enable-mutable-globals --enable-nontrapping-float-to-int \
        -o "$out" "$wasm"
else
    echo "warning: wasm-opt not found, the module is not size-optimized" >&2
    cp "$wasm" "$out"
fi
ls -l "$out" | awk '{print "built", $9, "(" $5 " bytes)"}'
