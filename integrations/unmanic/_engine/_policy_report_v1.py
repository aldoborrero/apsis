"""Validate the read-only policy plan projection; retain only bounded counters."""

import json
import re

LIMIT = 512 * 1024
ID = re.compile(r"[a-z][a-z0-9_-]{0,47}")
DIGEST = re.compile(r"[0-9a-f]{64}")
_CODE = re.compile(r"[a-z][a-z0-9_]{0,63}")
_ORIGINS = {
    "reorder_audio",
    "audio_order",
    "prefer_original_audio",
    "audio_title",
    "rules",
    "video",
}
_OPERATIONS = {
    "assessed": ("noop", "metadata_only"),
    "review": (None, "metadata_only", "remux", "transcode"),
    "blocked": (None,),
}
_BLOCKS = {
    "source_mismatch",
    "inventory",
    "incomplete_join",
    "capture_limit",
    "rule_conflict",
    "predicate_error",
    "invalid_projection",
}
_LIMITS = {
    "when_bytes",
    "opening_delimiters",
    "nodes",
    "depth",
    "literal_bytes",
    "tracks",
    "field_bytes",
    "fact_bytes",
    "evaluations",
    "node_visits",
    "trace_bytes",
}


def check(ok):
    if not ok:
        raise ValueError("invalid_observation")


def _unique(pairs):
    result = dict(pairs)
    check(len(pairs) == len(result))
    return result


def _keys(obj, keys):
    check(type(obj) is dict and obj.keys() == keys)


def _v1(value):
    check(type(value) is int and value == 1)


def _rows(items):
    check(type(items) is list)
    seen = set()
    for row in items:
        _keys(row, {"scope", "uid", "field", "reason"})
        scope, uid = row["scope"], row["uid"]
        if scope == "file":
            check(uid is None)
        else:
            check(scope in ("audio", "subtitle", "video"))
            check(
                type(uid) is str
                and re.fullmatch(r"[1-9][0-9]{0,19}", uid)
                and int(uid) < 2**64
            )
        field, reason = row["field"], row["reason"]
        check(_CODE.fullmatch(field) and _CODE.fullmatch(reason))
        seen.add((scope, uid, field, reason))
    check(len(seen) == len(items))
    return len(items)


def summary(raw, library, revision, source):
    # The CLI emits one compact, UTF-8, LF-terminated envelope. All admitted
    # plan fields are ASCII; do not strip/truncate oversized or trailing data.
    check(0 < len(raw) <= LIMIT + 128 and raw.endswith(b"\n") and raw.count(b"\n") == 1)
    wire = json.loads(raw.decode("utf-8"), object_pairs_hook=_unique)
    _keys(wire, {"schema_version", "command", "ok", "result"})
    _v1(wire["schema_version"])
    check(wire["command"] == "policy" and wire["ok"] is True)
    r = wire["result"]
    _keys(
        r,
        {
            "plan_version",
            "revision",
            "library",
            "profile",
            "source",
            "status",
            "operation",
            "capability",
            "preservation",
            "origins",
            "reasons",
            "reviews",
            "blocker",
        },
    )
    _v1(r["plan_version"])
    check(
        r["library"] == library
        and r["revision"] == revision
        and ID.fullmatch(r["profile"])
    )
    check(
        r["capability"] == "unverified"
        and r["preservation"] == "retain_all_except_explicit_changes"
    )
    status, op, blocker = r["status"], r["operation"], r["blocker"]
    check(status in _OPERATIONS and op in _OPERATIONS[status])
    _keys(r["origins"], _ORIGINS)
    check(all(v is None or ID.fullmatch(v) for v in r["origins"].values()))
    reasons, reviews = _rows(r["reasons"]), _rows(r["reviews"])
    check((status == "review") == bool(reviews))
    if status == "blocked":
        check(not reasons and type(blocker) is dict)
        if blocker.get("code") == "limit_exceeded":
            _keys(blocker, {"code", "limit"})
            check(blocker["limit"] in _LIMITS)
        else:
            _keys(blocker, {"code"})
            check(blocker["code"] in _BLOCKS)
    else:
        check(blocker is None and (op is None or reasons > 0))
    check(
        r["source"] == source
        or (
            r["source"] is None
            and status == "blocked"
            and blocker["code"] == "source_mismatch"
        )
    )
    compact = json.dumps(r, separators=(",", ":")).encode("ascii")
    check(len(compact) <= LIMIT and compact in raw)
    return status, op or "none", reasons, reviews
