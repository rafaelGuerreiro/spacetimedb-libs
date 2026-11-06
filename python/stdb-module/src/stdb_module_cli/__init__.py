"""Command line tool: builds and publishes a Python SpacetimeDB module.

    stdb-module build my_module/ -o my_module.wasm
    stdb-module publish my_module/ my-database --server http://localhost:3000

The module directory holds the `.py` files. `main.py` is the entry point and must import the others.
Building needs a Rust toolchain with the `wasm32-unknown-unknown` target, and `wasm-opt` to shrink the result.
This tool is not part of the module: it is never frozen into the wasm.
"""

import argparse
import os
import shutil
import subprocess
import sys
from collections.abc import Callable, Sequence
from pathlib import Path

RUNTIME_ENV = "STDB_MODULE_RUNTIME"
WASM_TARGET = "wasm32-unknown-unknown"
ENTRY_POINT = "main.py"
# Only features the SpacetimeDB host accepts. `--all-features` produces a module the host rejects.
WASM_OPT_FEATURES = (
    "--enable-bulk-memory",
    "--enable-sign-ext",
    "--enable-mutable-globals",
    "--enable-nontrapping-float-to-int",
)

Runner = Callable[[Sequence[str], Path], int]


class BuildError(Exception):
    """Something the person building the module can fix. Printed without a traceback."""


def _run(command: Sequence[str], cwd: Path) -> int:
    return subprocess.run(command, cwd=cwd, check=False).returncode


def runtime_dir() -> Path:
    """The Rust runtime crate. It is next to the package in a repository checkout."""
    configured = os.environ.get(RUNTIME_ENV)
    path = Path(configured) if configured else Path(__file__).resolve().parents[2] / "runtime"
    if not (path / "Cargo.toml").is_file():
        raise BuildError(
            f"the runtime crate was not found at {path}. "
            f"Use a checkout of the repository, or set {RUNTIME_ENV} to its runtime/ directory"
        )
    return path


def stage_module(module_dir: Path, runtime: Path) -> list[str]:
    """Copy the module's `.py` files to where the runtime freezes them. Returns the staged file names."""
    if not (module_dir / ENTRY_POINT).is_file():
        raise BuildError(f"{module_dir / ENTRY_POINT} not found, it is the module's entry point")
    staging = runtime / "user"
    for leftover in staging.iterdir():
        if leftover.name == ".gitkeep":
            continue
        if leftover.is_dir():
            shutil.rmtree(leftover)
        else:
            leftover.unlink()
    staged = []
    for source in sorted(module_dir.rglob("*.py")):
        relative = source.relative_to(module_dir)
        target = staging / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target)
        staged.append(relative.as_posix())
    return staged


def cargo_command() -> list[str]:
    return ["cargo", "build", "--release", "--target", WASM_TARGET]


def optimize_command(wasm: Path, out: Path) -> list[str]:
    return ["wasm-opt", "-Oz", *WASM_OPT_FEATURES, "-o", str(out), str(wasm)]


def publish_command(wasm: Path, database: str, extra: Sequence[str]) -> list[str]:
    return ["spacetime", "publish", "--bin-path", str(wasm), database, *extra]


def _check(code: int, command: Sequence[str]) -> None:
    if code != 0:
        raise BuildError(f"`{' '.join(command)}` failed with exit code {code}")


def build(
    module_dir: Path,
    out: Path,
    *,
    runtime: Path,
    run: Runner = _run,
    which: Callable[[str], str | None] = shutil.which,
) -> Path:
    """Build `module_dir` into the wasm file `out`."""
    if which("cargo") is None:
        raise BuildError("cargo not found. Install Rust, then run `rustup target add wasm32-unknown-unknown`")
    stage_module(module_dir, runtime)
    command = cargo_command()
    _check(run(command, runtime), command)
    wasm = runtime / "target" / WASM_TARGET / "release" / "stdb_py_runtime.wasm"
    out.parent.mkdir(parents=True, exist_ok=True)
    if which("wasm-opt") is None:
        print("warning: wasm-opt not found, the module is not size-optimized", file=sys.stderr)
        shutil.copyfile(wasm, out)
    else:
        command = optimize_command(wasm, out)
        _check(run(command, runtime), command)
    return out


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="stdb-module", description="Build and publish a Python SpacetimeDB module.")
    commands = parser.add_subparsers(dest="command", required=True)
    build_parser = commands.add_parser("build", help="build a module into a wasm file")
    build_parser.add_argument("module_dir", type=Path)
    build_parser.add_argument("-o", "--out", type=Path, help="output file, default: <module_dir name>.wasm")
    publish_parser = commands.add_parser("publish", help="build a module and publish it with `spacetime publish`")
    publish_parser.add_argument("module_dir", type=Path)
    publish_parser.add_argument("database")
    publish_parser.add_argument("publish_args", nargs=argparse.REMAINDER, help="passed on to `spacetime publish`")
    return parser


def main(argv: Sequence[str] | None = None, *, run: Runner = _run) -> int:
    args = _parser().parse_args(argv)
    module_dir: Path = args.module_dir.resolve()
    try:
        if args.command == "build":
            out = (args.out or Path.cwd() / f"{module_dir.name}.wasm").resolve()
            print(f"built {build(module_dir, out, runtime=runtime_dir(), run=run)} ({out.stat().st_size} bytes)")
            return 0
        out = Path.cwd() / f"{module_dir.name}.wasm"
        wasm = build(module_dir, out, runtime=runtime_dir(), run=run)
        command = publish_command(wasm, args.database, args.publish_args)
        _check(run(command, Path.cwd()), command)
    except BuildError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
