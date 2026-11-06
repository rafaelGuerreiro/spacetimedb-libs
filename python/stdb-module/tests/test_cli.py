from collections.abc import Callable, Sequence
from pathlib import Path

import pytest

from stdb_module_cli import (
    BuildError,
    build,
    cargo_command,
    main,
    optimize_command,
    publish_command,
    runtime_dir,
    stage_module,
)


@pytest.fixture
def runtime(tmp_path: Path) -> Path:
    path = tmp_path / "runtime"
    (path / "user").mkdir(parents=True)
    (path / "user" / ".gitkeep").write_text("")
    (path / "Cargo.toml").write_text("")
    return path


@pytest.fixture
def module_dir(tmp_path: Path) -> Path:
    path = tmp_path / "my_module"
    (path / "pkg").mkdir(parents=True)
    (path / "main.py").write_text("import pkg.helpers\n")
    (path / "pkg" / "__init__.py").write_text("")
    (path / "pkg" / "helpers.py").write_text("X = 1\n")
    (path / "notes.txt").write_text("not python")
    return path


class RecordingRunner:
    def __init__(self, fail_on: str | None = None) -> None:
        self.calls: list[tuple[list[str], Path]] = []
        self._fail_on = fail_on

    def __call__(self, command: Sequence[str], cwd: Path) -> int:
        self.calls.append((list(command), cwd))
        return 1 if self._fail_on == command[0] else 0


def _with_tools(*tools: str) -> Callable[[str], str | None]:
    return lambda name: f"/usr/bin/{name}" if name in tools else None


def _fake_wasm(runtime: Path) -> Path:
    wasm = runtime / "target" / "wasm32-unknown-unknown" / "release" / "stdb_py_runtime.wasm"
    wasm.parent.mkdir(parents=True)
    wasm.write_bytes(b"\0asm")
    return wasm


def test_stage_copies_only_python_files_and_keeps_the_layout(runtime: Path, module_dir: Path) -> None:
    staged = stage_module(module_dir, runtime)

    assert staged == ["main.py", "pkg/__init__.py", "pkg/helpers.py"]
    assert (runtime / "user" / "pkg" / "helpers.py").read_text() == "X = 1\n"
    assert not (runtime / "user" / "notes.txt").exists()


def test_stage_removes_files_of_the_previous_module_but_not_the_placeholder(runtime: Path, module_dir: Path) -> None:
    (runtime / "user" / "old.py").write_text("")
    (runtime / "user" / "old_pkg").mkdir()
    (runtime / "user" / "old_pkg" / "x.py").write_text("")

    stage_module(module_dir, runtime)

    assert sorted(p.name for p in (runtime / "user").iterdir()) == [".gitkeep", "main.py", "pkg"]


def test_stage_needs_main_py(runtime: Path, tmp_path: Path) -> None:
    empty = tmp_path / "empty"
    empty.mkdir()

    with pytest.raises(BuildError, match=r"main\.py not found"):
        stage_module(empty, runtime)


def test_build_runs_cargo_then_wasm_opt_and_writes_the_output(runtime: Path, module_dir: Path, tmp_path: Path) -> None:
    runner = RecordingRunner()
    _fake_wasm(runtime)
    out = tmp_path / "out" / "m.wasm"

    build(module_dir, out, runtime=runtime, run=runner, which=_with_tools("cargo", "wasm-opt"))

    assert [call[0][0] for call in runner.calls] == ["cargo", "wasm-opt"]
    assert runner.calls[0] == (cargo_command(), runtime)
    assert runner.calls[1][0] == optimize_command(
        runtime / "target" / "wasm32-unknown-unknown" / "release" / "stdb_py_runtime.wasm", out
    )


def test_build_without_wasm_opt_copies_the_unoptimized_wasm(
    runtime: Path, module_dir: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    runner = RecordingRunner()
    _fake_wasm(runtime)
    out = tmp_path / "m.wasm"

    build(module_dir, out, runtime=runtime, run=runner, which=_with_tools("cargo"))

    assert out.read_bytes() == b"\0asm"
    assert "wasm-opt not found" in capsys.readouterr().err


def test_build_needs_cargo(runtime: Path, module_dir: Path, tmp_path: Path) -> None:
    with pytest.raises(BuildError, match="cargo not found"):
        build(module_dir, tmp_path / "m.wasm", runtime=runtime, run=RecordingRunner(), which=_with_tools())


def test_a_failing_command_is_reported_with_its_exit_code(runtime: Path, module_dir: Path, tmp_path: Path) -> None:
    with pytest.raises(BuildError, match=r"cargo build.*failed with exit code 1"):
        build(
            module_dir,
            tmp_path / "m.wasm",
            runtime=runtime,
            run=RecordingRunner(fail_on="cargo"),
            which=_with_tools("cargo"),
        )


def test_wasm_opt_uses_only_host_safe_features() -> None:
    command = optimize_command(Path("in.wasm"), Path("out.wasm"))

    assert "--all-features" not in command
    assert "--enable-bulk-memory" in command


def test_publish_passes_extra_arguments_to_spacetime() -> None:
    assert publish_command(Path("m.wasm"), "db", ["--server", "local"]) == [
        "spacetime",
        "publish",
        "--bin-path",
        "m.wasm",
        "db",
        "--server",
        "local",
    ]


def test_runtime_dir_can_be_set_and_is_checked(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("STDB_MODULE_RUNTIME", str(tmp_path))
    with pytest.raises(BuildError, match="runtime crate was not found"):
        runtime_dir()

    (tmp_path / "Cargo.toml").write_text("")
    assert runtime_dir() == tmp_path


def test_main_reports_build_errors_without_a_traceback(
    runtime: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setenv("STDB_MODULE_RUNTIME", str(runtime))
    empty = tmp_path / "empty"
    empty.mkdir()

    code = main(["build", str(empty)], run=RecordingRunner())

    assert code == 1
    assert "error:" in capsys.readouterr().err
