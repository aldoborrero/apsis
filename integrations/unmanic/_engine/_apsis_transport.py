"""Bounded Linux transport shared by the two read-only CLI clients."""

import os
import selectors
import subprocess
import sys
import time
from pathlib import Path

TIMEOUT = 65  # two serial probes with 30 s each
STDERR = 64 * 1024
_SUPERVISOR = Path(__file__).resolve().with_name("_apsis_child.py")


class CaptureFailure(Exception):
    """Only constant transport codes, not child output."""


def _capture(argv: tuple[str, ...], *, timeout: float, stdout: int, stderr: int):
    deadline = time.monotonic() + timeout
    with subprocess.Popen(
        (sys.executable, "-I", "-S", "-B", str(_SUPERVISOR), *argv),
        cwd="/",
        # Keep the subreaper alive outside the host process group. EOF on the
        # control pipe triggers cleanup on cancellation and caller death.
        start_new_session=True,
        env={"PATH": os.defpath, "LC_ALL": "C"},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as proc:
        try:
            out = bytearray()
            err_size = 0
            with selectors.DefaultSelector() as streams:
                for pipe in (proc.stdout, proc.stderr):
                    streams.register(pipe, selectors.EVENT_READ)
                while streams.get_map():
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise CaptureFailure("cli_timeout")
                    for key, _ in streams.select(remaining):
                        chunk = os.read(key.fd, 65536)
                        if not chunk:
                            streams.unregister(key.fileobj)
                        elif key.fileobj is proc.stderr:
                            err_size += len(chunk)
                            if err_size > stderr:
                                raise CaptureFailure("cli_limit")
                        else:
                            if len(out) + len(chunk) > stdout:
                                raise CaptureFailure("cli_limit")
                            out.extend(chunk)
            rc = proc.wait(timeout=max(0, deadline - time.monotonic()))
            if rc not in (0, 5):
                raise CaptureFailure("cli_failed")
            if err_size:
                raise CaptureFailure("cli_diagnostic")
            return rc, out
        except subprocess.TimeoutExpired:
            raise CaptureFailure("cli_timeout") from None
        finally:
            proc.stdin.close()  # cancel; supervisor kills the group and reaps probes
