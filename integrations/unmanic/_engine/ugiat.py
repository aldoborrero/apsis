"""Shared, stdlib-only Ugiat sampling policy and read-only evidence boundary."""

import hashlib
import hmac
import json
import math
import os
import stat
from contextlib import contextmanager
from pathlib import Path

MODEL_REV = "b363d2735cf642e3b14f40ef4cf102bab7cba38a"
MODEL_SHA = "b813abc6025aee304adacd5df27a6889ebee10bdb9643b84a87662a13b770564"
LABELS = ("es_ES", "es_LATAM")
POLICY = "blind-v2"
AUTH = "uid-hmac-v1"
MIN_TOKENS = 20
MIN_SCORE = 0.80


class Failure(Exception):
    """Only constant error codes, never tool diagnostics, paths or dialogue."""


def require(condition, code):
    if not condition:
        raise Failure(code)


def identity(st):
    return [st.st_dev, st.st_ctime_ns, st.st_ino, st.st_size, st.st_mtime_ns]


def windows(seconds, width):
    require(math.isfinite(seconds) and 4 <= seconds <= 86400, "bad_duration")
    duration = int(seconds)
    width = min(width, duration // 4)
    margin = duration // 20
    return [
        (start, width)
        for start in (margin, (duration - width) // 2, duration - margin - width)
    ]


def scores(values):
    # fastText 0.9.2 can print 1.00001 due to its log-probability epsilon.
    require(
        isinstance(values, dict)
        and set(values) == set(LABELS)
        and all(
            type(v) in (float, int) and math.isfinite(v) and 0 <= v <= 1.00002
            for v in values.values()
        ),
        "invalid_scores",
    )
    total = sum(values.values())
    require(abs(total - 1) <= 0.00005, "invalid_scores")
    return {label: values[label] / total for label in LABELS}


def aggregate(items):
    valid = [item["probabilities"] for item in items if item["probabilities"]]
    if len(valid) < 2:
        return None, "insufficient"
    winners = {max(p, key=p.get) for p in valid}
    if len(winners) != 1:
        return None, "discordant"
    (winner,) = winners
    if any(p[winner] < MIN_SCORE or p[winner] <= min(p.values()) for p in valid):
        return None, "weak"
    return winner, "agreement"


def bindings(inventory, path, width):
    """Require a unique source UID -> global ffprobe index -> 0:s:N chain."""
    actual = source_identity(path)
    require(actual == inventory.get("source_identity"), "source_changed")
    # Keep unsigned standalone evaluation independent of the MKV adapter.
    from .inventory import linguistic_mapping

    by_index = linguistic_mapping(inventory)
    ff = inventory["ffprobe"]
    spans = windows(float(ff["format"]["duration"]), width)
    # Count every subtitle, including ambiguous non-targets and bitmap tracks.
    subs = [s for s in ff["streams"] if s["codec_type"] == "subtitle"]
    result = {}
    for i, stream in enumerate(subs):
        if stream["codec_name"] not in ("subrip", "ass"):
            continue
        if stream.get("tags", {}).get("language", "").lower().split("-")[0] not in (
            "es",
            "spa",
        ):
            continue
        require(stream["index"] in by_index, "ambiguous_subtitle")
        p = by_index[stream["index"]]
        # All identity material is hashed into the lookup key, never persisted as titles.
        result[i] = [
            p["uid"],
            stream["index"],
            stream["codec_name"],
            p.get("language"),
            p.get("language_ietf"),
            p.get("track_name"),
        ]
    return spans, result


def mapping_diagnostics(inventory):
    """For a successful binding only, never persisted in a signed summary."""
    return {
        "mapping_scope": "subtitle_only" if inventory["blockers"] else "complete",
        "inventory_blockers": list(inventory["blockers"]),
    }


def source_identity(path):
    require(os.path.realpath(path, strict=True) == os.fspath(path), "unsafe_source")
    st = os.lstat(path)
    require(stat.S_ISREG(st.st_mode), "unsafe_source")
    return identity(st)


def cache_path(directory, identity, index, spans, requested_width, binding=None):
    if not directory:
        return None
    key = [
        POLICY,
        MODEL_REV,
        MODEL_SHA,
        MIN_TOKENS,
        MIN_SCORE,
        identity,
        index,
        spans,
        requested_width,
    ]
    if binding is not None:
        key.extend([AUTH, binding])
    return directory / (hashlib.sha256(json.dumps(key).encode()).hexdigest() + ".json")


@contextmanager
def private_directory(path):
    """Walk trusted ancestors without following links; pin the final directory."""
    path = Path(path)
    require(
        path.anchor == "/" and ".." not in path.parts and path != Path("/"),
        "unsafe_directory",
    )
    flags = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_PATH
    fd = os.open("/", flags)
    try:
        for part in path.parts[1:]:
            child = os.open(part, flags, dir_fd=fd)
            os.close(fd)
            fd = child
            st = os.fstat(fd)
            sticky = st.st_uid == 0 and st.st_mode & stat.S_ISVTX
            require(
                st.st_uid in (0, os.geteuid()) and (sticky or not st.st_mode & 0o022),
                "unsafe_directory",
            )
        require(not st.st_mode & 0o077, "unsafe_directory")
        yield fd
    finally:
        os.close(fd)


def private_read(path, limit):
    with private_directory(path.parent) as directory:
        fd = os.open(
            path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory
        )
        try:
            st = os.fstat(fd)
            require(
                stat.S_ISREG(st.st_mode)
                and st.st_uid in (0, os.geteuid())
                and st.st_nlink == 1
                and stat.S_IMODE(st.st_mode) in (0o400, 0o600),
                "unsafe_permissions",
            )
            require(0 < st.st_size <= limit, "invalid_size")
            data = os.read(fd, limit + 1)
            require(
                len(data) == st.st_size and identity(os.fstat(fd)) == identity(st),
                "changed_entry",
            )
            return data
        finally:
            os.close(fd)


def read_secret(path):
    secret = private_read(Path(path), 32)
    require(len(secret) == 32, "invalid_key")
    return secret


def encode(payload):
    return json.dumps(
        payload, sort_keys=True, separators=(",", ":"), allow_nan=False
    ).encode()


def authenticated(payload, secret):
    raw = encode(payload)
    return dict(payload, mac=hmac.digest(secret, raw, "sha256").hex())


def decode(raw, key, spans, secret=None):
    value = json.loads(raw)
    if secret is not None:
        # Reject duplicate fields, alternate encodings and trailing bytes.
        require(raw == encode(value), "invalid_entry")
        mac = value.pop("mac")
        require(
            hmac.compare_digest(mac, authenticated(value, secret)["mac"]), "invalid_mac"
        )
    require(
        set(value) == {"key", "baseline", "windows"} and value["key"] == key,
        "wrong_binding",
    )
    baseline = value["baseline"]
    require(set(baseline) == {"hint", "reason", "distinct_markers"}, "invalid_entry")
    require(baseline["hint"] in (None, "es-es", "es-419"), "invalid_entry")
    require(
        baseline["reason"] in ("insufficient", "mixed", "lexical_only"), "invalid_entry"
    )
    counts = baseline["distinct_markers"]
    require(
        set(counts) == {"es-es", "es-419"}
        and all(type(n) is int and 0 <= n <= 6 for n in counts.values()),
        "invalid_entry",
    )
    items = value["windows"]
    require(isinstance(items, list) and len(items) == 3, "invalid_entry")
    for item, (start, width) in zip(items, spans, strict=True):
        require(
            set(item) == {"start_s", "duration_s", "tokens", "probabilities"},
            "invalid_entry",
        )
        require(
            type(item["start_s"]) is int
            and type(item["duration_s"]) is int
            and (item["start_s"], item["duration_s"]) == (start, width),
            "wrong_sampling",
        )
        require(
            type(item["tokens"]) is int and 0 <= item["tokens"] <= 3000, "invalid_entry"
        )
        if item["tokens"] >= MIN_TOKENS:
            item["probabilities"] = scores(item["probabilities"])
        else:
            require(item["probabilities"] is None, "invalid_entry")
    return {"windows": items, "baseline": baseline}


def signed_entry(path, spans, secret):
    try:
        return decode(private_read(path, 4096), path.stem, spans, secret)
    except FileNotFoundError:
        raise Failure("missing_or_stale") from None
    except OSError:
        raise Failure("unsafe_or_unreadable") from None
    except (
        ValueError,
        KeyError,
        TypeError,
        AttributeError,
        OverflowError,
        RecursionError,
    ):
        raise Failure("invalid_entry") from None
