"""Isolated lab hook doubles; not an installed Unmanic plugin or a queue worker."""

import hashlib
import logging
import os
import stat
from dataclasses import dataclass
from pathlib import Path

_LOG = logging.getLogger(__name__)


def _canonical(value):
    if type(value) is not str or len(os.fsencode(value)) > 4096:
        raise ValueError
    path = Path(value)
    if not path.is_absolute() or str(path) != value or ".." in path.parts:
        raise ValueError
    return path


def _stamp(st):
    return st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns


def _source_id(stamp):
    # Correlate Rust's opaque stat token with the held descriptor. Not a hash
    # of media bytes, a ticket, or an identity usable in a subsequent hook.
    h = hashlib.sha256(b"apsis:source-stat:v1\0")
    for i, n in enumerate(stamp):
        h.update(n.to_bytes(8 if i < 3 else 16, "big", signed=i >= 3))
    return h.hexdigest()


@dataclass(frozen=True)
class _Settings:
    binary: Path
    config: Path
    revision: str
    libraries: tuple[tuple[Path, str], ...]


def _settings(raw):
    from ._engine import _policy_report_v1 as report

    check = report.check
    check(
        type(raw) is dict
        and raw.keys() == {"mode", "binary", "config", "revision", "libraries"}
    )
    check(raw["mode"] == "dry_run" and report.DIGEST.fullmatch(raw["revision"]))
    binary, config = _canonical(raw["binary"]), _canonical(raw["config"])
    check(binary != config)
    roots = raw["libraries"]
    check(type(roots) is list and 1 <= len(roots) <= 64)
    associations = []
    for association in roots:
        check(type(association) is dict and association.keys() == {"root", "id"})
        root, library = _canonical(association["root"]), association["id"]
        check(report.ID.fullmatch(library) and root != root.parent)
        check(not binary.is_relative_to(root) and not config.is_relative_to(root))
        check(
            not any(
                r.is_relative_to(root) or root.is_relative_to(r)
                for r, _ in associations
            )
        )
        associations.append((root, library))
    return _Settings(binary, config, raw["revision"], tuple(associations))


def _observe(settings: _Settings, data, worker):
    # This entry point imports only the isolated wire decoder and transport.
    # Even an import/config error cannot dispatch to plugin.py.
    from ._engine import _apsis_transport as transport
    from ._engine import _policy_report_v1 as report

    check = report.check
    origin = _canonical(data["original_file_path" if worker else "path"])
    if worker:
        check(
            _canonical(data["file_in"]) == origin
        )  # no reclassification of staging paths
    # Exactly one explicit root must contain the origin. Never guess by name.
    ((root, library),) = (a for a in settings.libraries if a[0] in origin.parents)
    binary, config = settings.binary, settings.config

    def snapshot():
        for path in (root, origin, binary, config):
            check(path.resolve(strict=True) == path)
        rs, bs, cs, fs = (p.stat() for p in (root, binary, config, origin))
        check(
            stat.S_ISDIR(rs.st_mode)
            and rs.st_uid == os.geteuid()
            and not rs.st_mode & 0o077
        )
        check(stat.S_ISREG(bs.st_mode) and os.access(binary, os.X_OK))
        check(stat.S_ISREG(cs.st_mode) and 0 < cs.st_size <= 64 * 1024)
        check(
            stat.S_ISREG(fs.st_mode) and fs.st_nlink == 1 and fs.st_uid == os.geteuid()
        )
        return tuple(_stamp(s) for s in (rs, bs, cs, fs))

    before = snapshot()
    fd = os.open(origin, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    try:
        check(before[-1] == _stamp(os.fstat(fd)))
        argv = (
            str(binary),
            "policy",
            "plan",
            "--config",
            str(config),
            "--library",
            library,
            "--",
            str(origin),
        )
        rc, raw = transport._capture(
            argv,
            timeout=transport.TIMEOUT,
            stdout=report.LIMIT + 128,
            stderr=transport.STDERR,
        )
        check(rc == 0 and snapshot() == before and _stamp(os.fstat(fd)) == before[-1])
        return report.summary(raw, library, settings.revision, _source_id(before[-1]))
    finally:
        os.close(fd)


class PolicyLab:
    """Explicit settings for a private simulation. Hooks return host data untouched."""

    def __init__(self, settings):
        try:
            self._settings = _settings(
                settings
            )  # pin an independent immutable configuration
        except Exception:  # noqa: BLE001 -- invalid or unavailable config never selects another entry
            self._settings = None

    def _hook(self, data, worker):
        try:
            if self._settings is None:
                raise ValueError
            status, operation, reasons, reviews = _observe(self._settings, data, worker)
        except Exception:  # noqa: BLE001 -- fail closed at the external hook boundary
            # This is the hook boundary: no raw exceptions, subprocess stderr,
            # last-known-good decision, or alternative planner on *any* error.
            status, operation, reasons, reviews = "abstained", "none", 0, 0
        _LOG.info(
            "policy_lab hook=%s status=%s operation=%s reasons=%d reviews=%d",
            "worker" if worker else "scan",
            status,
            operation,
            reasons,
            reviews,
        )
        return data

    def on_library_management_file_test(self, data):
        return self._hook(data, False)

    def on_worker_process(self, data):
        return self._hook(data, True)
