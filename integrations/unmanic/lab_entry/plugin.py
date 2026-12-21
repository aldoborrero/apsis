"""Local-only Unmanic-style entry. No settings UI, install hook or writer."""

import importlib.util
import os
import stat
import sys
import tomllib
from pathlib import Path

_ROOT = Path(__file__).resolve(strict=True).parent


def _runtime():
    # A host may import plugin.py by filename, without any package context.
    # Bind the one adjacent private package by file, never by ambient sys.path.
    # Register it for dataclasses and its own relative imports. Reject reuse
    # (including a second load under the same name); use a fresh lab process.
    name = __name__ + "._apsis_policy_plan_lab_runtime"
    path = _ROOT / "_apsis_policy_plan_lab_runtime" / "__init__.py"
    spec = importlib.util.spec_from_file_location(name, path)
    if (
        spec is None
        or spec.loader is None
        or any(n == name or n.startswith(name + ".") for n in sys.modules)
    ):
        raise ImportError("policy_lab_runtime_unavailable")
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    try:
        spec.loader.exec_module(module)
    except Exception:  # noqa: BLE001 -- never substitute a host module or expose diagnostics
        del sys.modules[name]
        raise ImportError("policy_lab_runtime_unavailable") from None
    return module


def _read_settings():
    # The private assembler never ships this file. Only a disposable host
    # fixture may supply it, before import. No environment or search path.
    root = _ROOT
    parent = root.parent
    if (
        root.name != "apsis_policy_plan_lab"
        or parent.parent != Path("/tmp")
        or not parent.name.startswith("apsis-entry-")
    ):
        return None  # never enable a copy in a normal plugin directory
    for directory in (root, parent):
        st = directory.stat()
        if st.st_uid != os.geteuid() or st.st_mode & 0o077:
            return None
    fd = os.open(
        root / "lab-settings.toml", os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW
    )
    try:
        st = os.fstat(fd)
        if not (
            stat.S_ISREG(st.st_mode)
            and st.st_uid == os.geteuid()
            and st.st_nlink == 1
            and not st.st_mode & 0o077
            and 0 < st.st_size <= 16 * 1024
        ):
            return None
        with os.fdopen(fd, "rb", closefd=False) as stream:
            raw = stream.read(16 * 1024 + 1)
        end = os.fstat(fd)
        named = (root / "lab-settings.toml").lstat()
        if (
            len(raw) != st.st_size
            or end.st_ctime_ns != st.st_ctime_ns
            or not os.path.samestat(named, st)
            or named.st_ctime_ns != st.st_ctime_ns
        ):
            return None
        return tomllib.loads(raw.decode("utf-8"))
    finally:
        os.close(fd)


def _start():
    try:
        settings = _read_settings()
    except Exception:  # noqa: BLE001 -- no legacy/last-known-good configuration
        settings = None
    return _runtime().PolicyLab(settings)


_LAB = _start()


def on_library_management_file_test(data):
    return _LAB.on_library_management_file_test(data)


def on_worker_process(data):
    return _LAB.on_worker_process(data)
