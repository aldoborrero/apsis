"""Private Linux supervisor. No media parsing or buffering; never a shell.

The caller drains stdout/stderr directly. Closing its control pipe (also on
caller death) cancels the group. Become a subreaper *here*, not in Unmanic:
orphaned probes are our children and can actually be waited for.
"""

import ctypes
import os
import select
import signal
import subprocess
import sys
from pathlib import Path


def main(argv):
    if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
        return 1
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, start_new_session=True)
    try:
        pidfd = os.pidfd_open(proc.pid)
        try:
            # Don't reap the group leader until after killpg (PID reuse).
            select.select([0, pidfd], [], [])
        finally:
            os.close(pidfd)
    finally:
        os.killpg(proc.pid, signal.SIGKILL)
        rc = proc.wait()
        # The group covers normal probes. Kill adopted children too in case
        # one established its own session. Repeat after reparenting each level.
        children = Path("/proc/thread-self/children")
        while True:
            try:
                waited, _ = os.waitpid(-1, os.WNOHANG)
            except ChildProcessError:
                break
            rc = 1  # A nominal success with abandoned probes is incomplete.
            if not waited:
                for pid in children.read_text().split():
                    os.kill(int(pid), signal.SIGKILL)
                    os.waitpid(int(pid), 0)
    return rc if rc >= 0 else 1


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError):
        sys.exit(1)
