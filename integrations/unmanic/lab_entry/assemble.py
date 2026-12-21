"""Assemble an inert, local-only artifact inside a fresh private temporary tree."""

import hashlib
import json
import sys
import tempfile
from contextlib import contextmanager
from pathlib import Path

_ID = "apsis_policy_plan_lab"
_HERE = Path(__file__).resolve().parent
_RUNTIME = "_apsis_policy_plan_lab_runtime"
# Exact bytes; no template substitution, vendoring or directory recursion.
_FILES = {
    "info.json": _HERE / "info.json",
    "plugin.py": _HERE / "plugin.py",
    f"{_RUNTIME}/__init__.py": _HERE.parent / "policy_lab.py",
    **{
        f"{_RUNTIME}/_engine/{name}": _HERE.parent / "_engine" / name
        for name in ("_apsis_transport.py", "_apsis_child.py", "_policy_report_v1.py")
    },
}


@contextmanager
def assembled():
    """No caller-selected destination; remove the private fixture on exit."""
    with tempfile.TemporaryDirectory(prefix="apsis-entry-", dir="/tmp") as temp:
        entry = Path(temp, _ID)
        entry.mkdir(mode=0o700)
        (entry / _RUNTIME).mkdir(mode=0o700)
        (entry / _RUNTIME / "_engine").mkdir(mode=0o700)
        for name, source in _FILES.items():
            target = entry / name
            with target.open("xb") as output:
                target.chmod(0o600)
                output.write(source.read_bytes())
        yield entry


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit("no arguments; no installation destination")
    with assembled() as artifact:
        print(
            json.dumps(
                {
                    name: hashlib.sha256((artifact / name).read_bytes()).hexdigest()
                    for name in sorted(_FILES)
                },
                sort_keys=True,
            )
        )
