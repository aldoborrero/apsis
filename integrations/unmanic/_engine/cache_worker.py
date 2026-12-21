"""Linux cache transaction for the synthetic host contract test ONLY.

Not registered with Unmanic. Neither off nor dry_run calls this module.
"""

import ctypes
import fcntl
import os
import stat
import subprocess
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory

from .inventory import inventory_file, tool_env
from .normalization import plan_normalization
from .preservation import LIMIT, manifest, require, validate


def _run(argv):
    result = subprocess.run(
        argv,
        check=True,
        timeout=120,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        env=tool_env(),
    )
    require(not result.stderr.strip(), "tool diagnostics")


def _remux(source, candidate, plan, segment_uid):
    ids = {t["before"]["uid"]: t["evidence"]["mkvmerge_id"] for t in plan["tracks"]}
    target = plan["desired"]["tracks"]
    require(
        len(target) == len(ids) and {t["uid"] for t in target} == set(ids),
        "track removal prohibited",
    )
    order = ",".join(f"0:{ids[t['uid']]}" for t in target)
    argv = [
        "mkvmerge",
        "--disable-track-statistics-tags",
        "--segment-uid",
        segment_uid,
        "--track-order",
        order,
        "-o",
        str(candidate),
    ]
    for kind in ("video", "audio", "subtitles"):
        selection = [str(ids[t["uid"]]) for t in target if t["type"] == kind]
        if selection:
            argv += ["--" + kind.rstrip("s") + "-tracks", ",".join(selection)]
        else:
            argv.append("--no-" + kind)
    _run([*argv, str(source)])


def _edits(plan):
    args = []
    for op in plan["operations"]:
        if op["code"] == "segment_title":
            args += ["--edit", "info", "--set", "title=" + op["after"]]
    for track in plan["tracks"]:
        before, after = track["before"], track["after"]
        if before == after:
            continue
        args += ["--edit", f"track:={before['uid']}"]
        if after["name"] != before["name"]:
            args += ["--set", "name=" + after["name"]]
        if any(before[k] != after[k] for k in ("language", "language_ietf")):
            # mkvpropedit sets both the legacy and the IETF field from BCP 47.
            args += ["--set", "language=" + after["language_ietf"]]
    return args


def _publish(candidate, output):
    # Linux renameat2(RENAME_NOREPLACE): even a late collision cannot clobber
    # another task's output. Unsupported kernel/libc/filesystem = failure.
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    if rename(-100, os.fsencode(candidate), -100, os.fsencode(output), 1):
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))


def identity(st):
    return st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns


def _check_file(path, expected=None):
    st = path.lstat()
    require(
        stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and 0 < st.st_size <= LIMIT,
        "unsafe file",
    )
    require(
        path == path.resolve(strict=True) and path.suffix.lower() == ".mkv",
        "unsafe path",
    )
    require(expected is None or identity(st) == expected, "changed file")
    return identity(st)


def run_fixture_task(data, preview_profile, facts=None):
    """Host double supplies a private task directory and scan-time source token.

    Return a no-op or a validated cache result. Raise on every failure; caller
    must not retry with the legacy command or post-process a failed task.
    """
    source, output, cache = (
        Path(data[key]) for key in ("file_in", "file_out", "cache_path")
    )
    require(str(source) == data["original_file_path"], "upstream output prohibited")
    expected = data["source_identity"]
    _check_file(source, expected)
    directory = cache.lstat()
    require(
        cache == cache.resolve(strict=True)
        and stat.S_ISDIR(directory.st_mode)
        and directory.st_uid == os.geteuid()
        and not directory.st_mode & 0o077
        and output.parent == cache
        and cache not in source.parents
        and output.suffix.lower() == ".mkv"
        and not os.path.lexists(output),
        "unsafe cache",
    )
    profile, facts = deepcopy((preview_profile, facts))
    with open(os.open(source, os.O_RDONLY | os.O_NOFOLLOW), "rb") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        require(identity(os.fstat(handle.fileno())) == expected, "changed source")
        inventory = inventory_file(source, "ffprobe", for_execution=True)
        plan = plan_normalization(inventory, profile, facts)
        route = plan["classification"]
        if route == "noop":
            return plan, None
        require(route in ("metadata", "remux"), "unsupported route")
        segment = inventory["mkv"]["container"]["properties"]
        before = [t["before"] for t in plan["tracks"]]
        proof = manifest(source, inventory, before, segment.get("title", ""))
        _check_file(source, expected)
        edits = _edits(plan)
        with TemporaryDirectory(dir=cache) as work:
            candidate = Path(work) / "candidate.mkv"
            # Only one intermediate, renamed in place. Reserve the full fixture
            # budget before handing free space back to the external writer.
            with candidate.open("xb") as dest:
                os.posix_fallocate(dest.fileno(), 0, LIMIT)
                if route == "metadata":
                    require(
                        dest.write(handle.read(LIMIT + 1)) == expected[2], "short copy"
                    )
                    dest.truncate()
            if route == "remux":
                candidate.unlink()
                _remux(source, candidate, plan, segment["segment_uid"])
                _check_file(candidate)
                if edits:
                    intermediate = inventory_file(
                        candidate, "ffprobe", for_execution=True
                    )
                    ordered = {t["uid"]: t for t in before}
                    original_headers = [
                        ordered[t["uid"]] for t in plan["desired"]["tracks"]
                    ]
                    require(
                        manifest(
                            candidate,
                            intermediate,
                            original_headers,
                            segment.get("title", ""),
                        )
                        == proof,
                        "unexpected remux result",
                    )
            if edits:
                _check_file(candidate)
                _run(["mkvpropedit", str(candidate), *edits])
            token = _check_file(candidate)
            result = inventory_file(candidate, "ffprobe", for_execution=True)
            repeat = validate(candidate, result, proof, plan["desired"], profile, facts)
            _check_file(candidate, token)
            require(
                identity(cache.lstat())[:2] == identity(directory)[:2], "changed cache"
            )
            _check_file(source, expected)
            _publish(candidate, output)
            return plan, repeat
