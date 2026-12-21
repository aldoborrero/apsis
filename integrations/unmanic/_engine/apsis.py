"""Bounded, read-only client of the Rust Media v1 contract (Linux)."""

import json
import os
import selectors
import stat
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

from .ugiat import Failure, identity, require

_TIMEOUT = 65  # two serial probes with 30 s each
_STDOUT = 8 * 1024 * 1024
_STDERR = 64 * 1024
_SUPERVISOR = Path(__file__).resolve().with_name("_apsis_child.py")
_KINDS = {"video", "audio", "subtitle", "attachment", "data", "other"}
_LIMITS = {
    "packet_payloads",
    "timing_and_cues",
    "attachment_bytes",
    "chapter_and_tag_trees",
    "dynamic_hdr_metadata",
}
_BLOCKERS = {
    "missing_evidence",
    "invalid_identity",
    "unproven_mapping",
    "conflict",
    "unsupported",
    "source_mismatch",
}


def _capture(binary, content, path):
    deadline = time.monotonic() + _TIMEOUT
    argv = [
        sys.executable,
        "-I",
        "-S",
        "-B",
        str(_SUPERVISOR),
        binary,
        "inspect",
        "--media-v1",
        content,
        "--",
        str(path),
    ]
    with subprocess.Popen(
        argv,
        cwd="/",
        # The host may stop its entire process group. Keep the subreaper alive
        # outside it so EOF on the control pipe still triggers cleanup.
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
                    require(remaining > 0, "cli_timeout")
                    for key, _ in streams.select(remaining):
                        chunk = os.read(key.fd, 65536)
                        if not chunk:
                            streams.unregister(key.fileobj)
                        elif key.fileobj is proc.stderr:
                            err_size += len(chunk)
                            require(err_size <= _STDERR, "cli_limit")
                        else:
                            require(len(out) + len(chunk) <= _STDOUT, "cli_limit")
                            out.extend(chunk)
            rc = proc.wait(timeout=max(0, deadline - time.monotonic()))
            require(rc in (0, 5), "cli_failed")
            require(not err_size, "cli_diagnostic")
            return rc, out
        except subprocess.TimeoutExpired:
            raise Failure("cli_timeout") from None
        finally:
            proc.stdin.close()  # cancel; supervisor kills the group and reaps probes


def _check(condition):
    require(condition, "invalid_media_v1")


def _object(pairs):
    value = dict(pairs)
    _check(len(value) == len(pairs))  # never silently overwrite an identity
    return value


def _uid(value):
    return (
        isinstance(value, str)
        and 0 < len(value) <= 20
        and value.isascii()
        and value.isdecimal()
        and value[0] != "0"
        and int(value) < 2**64
    )


def _index(value):
    return type(value) is int and 0 <= value < 2**32


def _strings(items):
    return isinstance(items, list) and all(isinstance(item, str) for item in items)


def _blockers(items):
    _check(isinstance(items, list))
    for item in items:
        _check(
            item["code"] in _BLOCKERS
            and isinstance(item["field"], str)
            and (item["uid"] is None or _uid(item["uid"]))
        )
    return bool(items)


def _coverage(inv, blocked):
    """Check references as reported; never infer or repair a mapping."""
    _check(
        isinstance(inv["tracks"], list)
        and isinstance(inv["streams"], list)
        and all(isinstance(inv[k], str) for k in ("ffprobe", "mkvmerge"))
    )
    streams = {}
    for stream in inv["streams"]:
        idx, kind = stream["global_index"], stream["kind"]
        _check(kind in _KINDS and isinstance(stream["ffprobe"], str))
        _check(_index(idx) or (blocked and idx is None))
        _check(blocked or idx not in streams)
        streams[idx] = kind
    uids, kinds, mapped, ids = Counter(), {}, set(), set()
    for track in inv["tracks"]:
        uid, kind, mapping, mid = (
            track["uid"],
            track["kind"],
            track["mapping"],
            track["mkvmerge_id"],
        )
        _check(kind in _KINDS and isinstance(track["mkvmerge"], str))
        _check(_uid(uid) or (blocked and uid is None))
        _check(_index(mid) or (blocked and mid is None))
        _check(blocked or mid not in ids)
        ids.add(mid)
        if mapping["status"] == "unique":
            idx = mapping["global_index"]
            _check(_index(idx) and _index(mapping["type_index"]))
            _check(blocked or (idx not in mapped and streams.get(idx) == kind))
            mapped.add(idx)
        else:
            _check(
                blocked and mapping["status"] in {"conflict", "ambiguous", "missing"}
            )
        uids[uid] += 1
        kinds[uid] = kind
    _check(blocked or all(n == 1 for n in uids.values()))
    _check(
        blocked
        or all(i in mapped for i, k in streams.items() if k in ("audio", "subtitle"))
    )
    return {
        u: k
        for u, k in kinds.items()
        if u and uids[u] == 1 and k in ("audio", "subtitle")
    }


def _advice_counts(advice, labels, kinds):
    _check(isinstance(advice, dict) and advice.keys() == kinds.keys())
    counts = Counter()
    for uid, row in advice.items():
        item = row["advice"]
        action = item["action"]
        _check(
            _strings(row["reasons"])
            and action in ("keep", "review", "propose_exclusion")
        )
        _check(labels[uid]["state"] == "consistent" or action == "review")
        if action == "keep":
            _check(
                all(
                    item[k] is None or isinstance(item[k], str)
                    for k in ("name", "language", "language_ietf")
                )
            )
        if action == "propose_exclusion":
            anchor = item["anchor_uid"]
            _check(
                kinds[uid] == kinds[anchor] == "subtitle"
                and advice[anchor]["advice"]["action"] == "keep"
            )
        counts[action] += 1
    return counts


def _summary(rc, raw, path, source, content):
    # Free text and serialized probe metadata never become counter keys or logs.
    wire = json.loads(
        raw.decode("utf8"),
        object_pairs_hook=_object,
        parse_constant=lambda _: _check(False),
    )
    _check(
        type(wire["schema_version"]) is int
        and wire["schema_version"] == 1
        and wire["command"] == "inspect"
    )
    if rc == 5:
        _check(raw.endswith(b"\n") and wire["ok"] is False and "result" not in wire)
        error = wire["error"]
        _check(isinstance(error["message"], str) and error["message"].strip())
        require(error["code"] == "media_type", "cli_failed")
        return "rust_out_of_scope", {}
    _check(rc == 0 and wire["ok"] is True and "error" not in wire)
    result = wire["result"]
    _check(result["input"] == str(path) and result["mode"] == "media_v1")
    manifest, lang, policy = result["manifest"], result["languages"], result["policy"]
    inv = manifest["inventory"]
    _check(_strings(manifest["unverified"]) and _LIMITS <= set(manifest["unverified"]))
    _check(policy["library"] == content)
    for report in (inv, lang, policy):
        require(
            all(report["source"][k] == v for k, v in source.items()), "source_changed"
        )
    ib, lb = _blockers(inv["blockers"]), _blockers(lang["blockers"])
    decision = policy["result"]
    blocked = decision["status"] == "blocked"
    if blocked:
        _check("by_uid" not in decision and _blockers(decision["blockers"]))
    else:
        _check(
            decision["status"] == "advisory"
            and "blockers" not in decision
            and not (ib or lb)
        )
    kinds = _coverage(inv, blocked)
    labels = lang["by_uid"]
    _check(isinstance(labels, dict) and labels.keys() == kinds.keys())
    for row in labels.values():
        _check(
            row["state"] in ("consistent", "uncertain", "conflict")
            and _strings(row["reasons"])
        )
    if blocked:
        return "rust_blocked", {}
    return "rust_advisory", {
        "rust_advice_tracks": _advice_counts(decision["by_uid"], labels, kinds)
    }


def inspect_media(binary, content, path, *, original=None, expected=None):
    """One observation of the original object; never inspect a worker substitute."""
    try:
        _check(binary and os.path.isabs(binary) and content in ("movie", "tv", "anime"))
        path = Path(path)
        original = Path(original) if original is not None else path
        require(all(p.suffix.lower() == ".mkv" for p in (original, path)), "not_mkv")
        resolved = path.resolve(strict=True)
        fd = os.open(original, os.O_RDONLY | os.O_NONBLOCK)
        try:
            st = os.fstat(fd)
            require(stat.S_ISREG(st.st_mode), "invalid_source")
            observed = identity(st)
            require(expected is None or expected == observed, "source_changed")

            def stable():
                require(
                    path.resolve(strict=True) == resolved
                    and all(
                        identity(s) == observed
                        for s in (
                            os.fstat(fd),
                            path.stat(),
                            original.stat(),
                            resolved.stat(),
                        )
                    ),
                    "source_changed",
                )

            stable()
            rc, raw = _capture(binary, content, resolved)
            source = {
                "device": str(st.st_dev),
                "inode": str(st.st_ino),
                "size": str(st.st_size),
                "mtime_ns": str(st.st_mtime_ns),
                "ctime_ns": str(st.st_ctime_ns),
            }
            summary = _summary(rc, raw, resolved, source, content)
            stable()
            return summary
        finally:
            os.close(fd)
    except Failure:
        raise
    except (
        ValueError,
        KeyError,
        TypeError,
        RecursionError,
        OverflowError,
        AttributeError,
        IndexError,
    ):
        raise Failure("invalid_media_v1") from None
    except (RuntimeError, OSError):
        raise Failure("cli_or_source_unavailable") from None
