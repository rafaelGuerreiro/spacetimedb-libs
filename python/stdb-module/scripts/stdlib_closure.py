#!/usr/bin/env python3
"""Lists the standard library modules to freeze into a module: the allowlist roots and what they import.

usage: scripts/stdlib_closure.py <path to RustPython's Lib> > runtime/stdlib-modules.txt

Only imports that run when the module is imported count (not the ones inside functions). The result must not
contain modules that need an OS or a clock (os, time, random, ...), because the wasm module has neither and
reducers must be deterministic. The script fails if one gets in.
"""

import ast
import sys
from collections.abc import Iterator
from pathlib import Path

# Pure Python modules that are useful in reducers. Add a root here, rerun the script, and run `cargo test`.
ROOTS = [
    "abc",
    "bisect",
    "collections",
    "collections.abc",
    "copy",
    "enum",
    "functools",
    "heapq",
    "json",
    "keyword",
    "numbers",
    "operator",
    "re",
    "reprlib",
    "string",
    "textwrap",
    "types",
    "typing",
]

EXPECTED_ARGS = 2  # the script name and the path to Lib

# Needs an OS, a clock, threads or I/O. Never freeze these.
FORBIDDEN = {"os", "time", "random", "datetime", "threading", "inspect", "subprocess", "socket", "tempfile", "secrets"}


def module_path(lib: Path, name: str) -> Path | None:
    base = lib.joinpath(*name.split("."))
    if (base / "__init__.py").exists():
        return base / "__init__.py"
    if base.with_suffix(".py").exists():
        return base.with_suffix(".py")
    return None


def import_time_imports(path: Path, name: str) -> set[str]:
    tree = ast.parse(path.read_text(encoding="utf8"))
    package = name if path.name == "__init__.py" else name.rpartition(".")[0]

    def is_main_guard(node: ast.AST) -> bool:
        return (
            isinstance(node, ast.If)
            and isinstance(node.test, ast.Compare)
            and isinstance(node.test.left, ast.Name)
            and node.test.left.id == "__name__"
        )

    def walk(node: ast.AST) -> Iterator[ast.AST]:
        for child in ast.iter_child_nodes(node):
            # Function bodies and `if __name__ == "__main__"` blocks do not run on import.
            if isinstance(child, ast.FunctionDef | ast.AsyncFunctionDef) or is_main_guard(child):
                continue
            yield child
            yield from walk(child)

    found: set[str] = set()
    for node in walk(tree):
        if isinstance(node, ast.Import):
            found.update(alias.name for alias in node.names)
        elif isinstance(node, ast.ImportFrom):
            parts = package.split(".") if package else []
            base_parts = parts[: len(parts) - (node.level - 1)] if node.level else []
            base = ".".join(base_parts + ([node.module] if node.module else []))
            if base:
                found.add(base)
                found.update(f"{base}.{alias.name}" for alias in node.names)
    return found


def closure(lib: Path) -> list[str]:
    seen: dict[str, Path] = {}
    todo = list(ROOTS)
    while todo:
        name = todo.pop()
        if name in seen:
            continue
        path = module_path(lib, name)
        if path is None:
            continue  # a native module, or an attribute that is not a module
        seen[name] = path
        parent = name.rpartition(".")[0]
        if parent:
            todo.append(parent)
        todo.extend(import_time_imports(path, name))
    return sorted(seen)


def main() -> int:
    if len(sys.argv) != EXPECTED_ARGS:
        print(__doc__, file=sys.stderr)
        return 2
    modules = closure(Path(sys.argv[1]))
    forbidden = sorted(m for m in modules if m.split(".")[0] in FORBIDDEN)
    if forbidden:
        print(f"error: the allowlist pulls in modules that need an OS or a clock: {forbidden}", file=sys.stderr)
        return 1
    print("\n".join(modules))
    return 0


if __name__ == "__main__":
    sys.exit(main())
