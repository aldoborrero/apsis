"""Load a closed, private artifact by filename. The child has no checkout on sys.path."""

import hashlib
import importlib.util
import json
import os
import stat
import subprocess
import sys
from pathlib import Path

import pytest

_HERE = Path(__file__).resolve().parents[1]
_REV = "ee2492b8355920e8934c8bdbd16de86c5901b085957c496368d894af9e9a6e2b"
_RUNTIME = "_apsis_policy_plan_lab_runtime"
_SPEC = importlib.util.spec_from_file_location(
    "lab_build", _HERE / "lab_entry/assemble.py"
)
_BUILD = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_BUILD)
_HOOKS = {"on_library_management_file_test", "on_worker_process"}


def _names(entry):
    return sorted(
        p.relative_to(entry).as_posix() for p in entry.rglob("*") if p.is_file()
    )


def test_exact_private_reproducible_assembly():
    sources = {
        "info.json": _HERE / "lab_entry/info.json",
        "plugin.py": _HERE / "lab_entry/plugin.py",
        _RUNTIME + "/__init__.py": _HERE / "policy_lab.py",
    }
    for name in ("_apsis_child.py", "_apsis_transport.py", "_policy_report_v1.py"):
        sources[f"{_RUNTIME}/_engine/{name}"] = _HERE / "_engine" / name
    with _BUILD.assembled() as first, _BUILD.assembled() as second:
        assert first != second and first.parent != second.parent
        for entry in (first, second):
            info = json.loads((entry / "info.json").read_bytes())
            assert info["id"] == entry.name == "apsis_policy_plan_lab"
            assert info["id"] != json.loads((_HERE / "info.json").read_bytes())["id"]
            assert info["compatibility"] == [2] and set(info["priorities"]) == _HOOKS
            assert _names(entry) == sorted(sources)
            assert stat.S_IMODE(entry.parent.stat().st_mode) == 0o700
            for child in (entry, *entry.rglob("*")):
                assert not child.is_symlink()
                assert stat.S_IMODE(child.stat().st_mode) == (
                    0o700 if child.is_dir() else 0o600
                )
            for name, source in sources.items():
                assert (entry / name).read_bytes() == source.read_bytes()
    assert not first.parent.exists() and not second.parent.exists()


# This script is passed as text, NOT imported from the checkout. The new
# interpreter loads exactly one info.json/plugin.py pair. No pytest, mock
# Unmanic module, repo path, source cwd, inherited environment or site deps.
_HOST = """
import copy, importlib.util, json, logging, os, sys
from pathlib import Path
entry, source, status, expected_processes, expected_binary = sys.argv[1:]
entry = Path(entry)
assert sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
assert sys.path and all(p and Path(p).is_relative_to(sys.base_prefix) for p in sys.path)
assert "PYTHONPATH" not in os.environ and Path.cwd() != entry
info = json.loads((entry / "info.json").read_bytes())
assert info["id"] == entry.name == "apsis_policy_plan_lab"
records = []
class Sink(logging.Handler):
    def emit(self, r): records.append(r.getMessage())
logging.getLogger().addHandler(Sink()); logging.getLogger().setLevel(logging.INFO)
calls = []
def audit(event, args):
    if event == 'subprocess.Popen': calls.append(args)
sys.addaudithook(audit)
# Standard direct-by-file import, without package setup or sys.path changes.
name = 'host_' + info['id']
spec = importlib.util.spec_from_file_location(name, entry / 'plugin.py')
plugin = importlib.util.module_from_spec(spec); sys.modules[name] = plugin
spec.loader.exec_module(plugin)
assert not calls
assert set(info['priorities']) == {'on_library_management_file_test', 'on_worker_process'}
scan = {'path': source, 'add_file_to_pending_tasks': False}
worker = {'original_file_path': source, 'file_in': source, 'file_out': 'not-a-destination',
          'exec_command': ['keep-other-plugin-decision'], 'repeat': True, 'file_move': False}
for hook, data in [('on_library_management_file_test', scan), ('on_worker_process', worker)]:
    before = copy.deepcopy(data)
    assert getattr(plugin, hook)(data) is data and data == before
assert len(calls) == int(expected_processes) and len(records) == 2
for i, event in enumerate(records):
    label = ('scan','worker')[i]
    if status == 'abstained':
        assert event == f'policy_lab hook={label} status=abstained operation=none reasons=0 reviews=0'
    else:
        import re
        assert re.fullmatch(fr'policy_lab hook={label} status=review operation=none reasons=[0-9]+ reviews=[1-9][0-9]*', event)
for exe, argv, cwd, env in calls:
    assert exe == sys.executable and tuple(argv[:4]) == (exe, '-I', '-S', '-B')
    assert Path(argv[4]) == entry / '_apsis_policy_plan_lab_runtime/_engine/_apsis_child.py'
    assert argv[5] == expected_binary
    assert list(argv[6:]) == ['policy','plan','--config',str(Path(source).parents[1]/'policy.toml'),'--library','movies','--',source]
    assert cwd == '/' and env == {'LC_ALL': 'C', 'PATH': os.defpath}
for module in tuple(sys.modules.values()):
    file = getattr(module, '__file__', None)
    if file not in (None, '<stdin>'):
        assert Path(file).is_relative_to(sys.base_prefix) or Path(file).is_relative_to(entry), file
assert not any(n.split('.')[0] in ('unmanic', 'pyflows', '_engine', 'pytest') for n in sys.modules)
assert sys.path and all(p and Path(p).is_relative_to(sys.base_prefix) for p in sys.path)
print(json.dumps({'callbacks':len(records),'queries':len(calls),'status':status}))
"""


def _host(entry, source, status, queries, cwd, binary=""):
    result = subprocess.run(
        [
            sys.executable,
            "-ISB",
            "-c",
            _HOST,
            str(entry),
            str(source),
            status,
            str(queries),
            binary,
        ],
        cwd=cwd,
        env={"LC_ALL": "C"},
        stdin=subprocess.DEVNULL,
        capture_output=True,
        check=False,
        timeout=145,
    )
    assert result.returncode == 0, result.stderr.decode(errors="replace")
    assert not result.stderr
    assert json.loads(result.stdout) == {
        "callbacks": 2,
        "queries": queries,
        "status": status,
    }


def _settings(binary, policy, root):
    # No active config in the distribution. Quoted synthetic fixture values,
    # used only inside this one temporary assembly before loading the module.
    q = json.dumps
    return (
        f'mode = "dry_run"\nbinary = {q(str(binary))}\nconfig = {q(str(policy))}\n'
        f'revision = "{_REV}"\n[[libraries]]\nroot = {q(str(root))}\nid = "movies"\n'
    )


@pytest.mark.parametrize(
    "case",
    [
        "absent",
        "duplicate",
        "invalid",
        "extra",
        "apply",
        "permissions",
        "symlink",
        "oversized",
        "fifo",
        "hardlink",
        "missing_transport",
        "wrong_layout",
    ],
)
def test_entry_inert_or_invalid(case, tmp_path):
    # Even if admission accidentally succeeded there is an accessible source,
    # executable and TOML: the independent child audit must see zero invocations.
    root = tmp_path / "private"
    root.mkdir(mode=0o700)
    media = root / "synthetic.mkv"
    media.write_bytes(b"synthetic")
    policy = tmp_path / "policy.toml"
    policy.write_bytes(b"# fake")
    binary = tmp_path / "inert-cli"
    binary.write_text(f"#!{sys.executable}\nraise SystemExit(4)\n")
    binary.chmod(0o700)
    raw = _settings(binary, policy, root)
    with _BUILD.assembled() as entry:
        sidecar = entry / "lab-settings.toml"
        if case == "fifo":
            os.mkfifo(sidecar, 0o600)
        elif case == "symlink":
            other = tmp_path / "settings.toml"
            other.write_text(raw)
            other.chmod(0o600)
            sidecar.symlink_to(other)
        elif case != "absent":
            if case == "duplicate":
                raw = 'mode = "dry_run"\n' + raw
            if case == "invalid":
                raw = "["
            if case == "extra":
                raw = "fallback = true\n" + raw
            if case == "apply":
                raw = raw.replace('"dry_run"', '"apply"')
            if case == "oversized":
                raw += "#" * (16 * 1024)
            sidecar.write_text(raw)
            sidecar.chmod(0o644 if case == "permissions" else 0o600)
            if case == "hardlink":
                os.link(sidecar, tmp_path / "other-link")
            if case == "missing_transport":
                (entry / _RUNTIME / "_engine/_apsis_transport.py").unlink()
            if case == "wrong_layout":
                # Still entirely in the original private temp, but no longer
                # the location admitted for opt-in. No installation or copy.
                nested = entry.parent / "unexpected"
                nested.mkdir(mode=0o700)
                entry = entry.rename(nested / entry.name)
        expected = _names(entry)
        _host(entry, media, "abstained", 0, tmp_path)
        assert _names(entry) == expected and media.read_bytes() == b"synthetic"


def test_packaged_hooks_read_only_real_policy(tmp_path):
    binary = os.environ.get("APSIS_TEST_CLI")
    if not binary:
        pytest.skip(
            "requires a pinned trusted Linux CLI and CPU tools in a private sandbox"
        )
    root = tmp_path / "private"
    root.mkdir(mode=0o700)
    media = root / "private ; source.mkv"
    subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=d=0.1",
            "-c:a",
            "flac",
            "-threads",
            "1",
            media,
        ],
        check=True,
        timeout=15,
    )
    policy = tmp_path / "policy.toml"
    policy.write_bytes((_HERE.parents[1] / "examples/unmanic/apsis.toml").read_bytes())
    with _BUILD.assembled() as entry:
        config = entry / "lab-settings.toml"
        config.write_text(_settings(binary, policy, root))
        config.chmod(0o600)

        def snapshot():
            files = [policy, media, *(entry / name for name in _names(entry))]
            return (
                [
                    (
                        p,
                        p.stat().st_ino,
                        p.stat().st_ctime_ns,
                        p.stat().st_mtime_ns,
                        hashlib.sha256(p.read_bytes()).digest(),
                    )
                    for p in files
                ],
                list(root.iterdir()),
                list(tmp_path.iterdir()),
            )

        before = snapshot()
        _host(entry, media, "review", 2, tmp_path, binary)
        assert snapshot() == before
