"""Bounded, read-only client of the Rust Media v1 contract (Linux)."""

import json
import os
import re
import selectors
import stat
import subprocess
import sys
import time
from collections import Counter, defaultdict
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

# A bounded reporting vocabulary, not a classifier. Unknown/free-text reasons
# are counted as `other`; they never become persistent keys.
_POLICY_REASONS = set(
    """
    language_conflict uncertain_language undeclared_language protected_role
    no_unique_retained_subtitle subtitle_not_proven_ordinary unclassified_language_or_region
    preserve_audio unverified_language_tag unverified_region audio_details_unverified
    existing_title regional_fallback retained_subtitle name_collision outside_language_policy
""".split()
)
_LANGUAGE_REASONS = set(
    """
    malformed_language_tag invalid_iso639 unspecified_language unrecognized_language
    uninterpreted_language_subtags multiple_languages_in_title negated_role_title
    invalid_metadata_object invalid_metadata_text probe_tag_disagreement language_disagreement
    missing_language script_disagreement region_disagreement region_unconfirmed invalid_role_flag
    flag_disagreement title_flag_disagreement caption_role_unconfirmed title_role_unconfirmed
    full_forced_disagreement mapping_conflict unproven_mapping
""".split()
)
_ROLES = {
    "full",
    "forced",
    "sdh",
    "closed_captions",
    "commentary",
    "signs_songs",
    "descriptive",
    "original",
}
_FIELDS = {"name", "language", "language_ietf"}
_PRESENCE = ("audio", "full_subtitles", "forced_subtitles")


def _count(details, series, key, n=1, unit="tracks"):
    if n:
        details[f"rust_{series}_{unit}"][key] += n
        details[f"rust_{series}_files"][key] = 1


def _source(report, expected):
    require(report["source"] == expected, "source_changed")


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


def _inventory_kinds(inv, blocked, details):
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
        _count(details, "mapping", f"{kind}:{mapping['status']}", unit="rows")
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


def _reason_counts(details, series, kind, reasons, known):
    _check(_strings(reasons))
    for code in {r if r in known else "other" for r in reasons}:
        _count(details, series, f"{kind}:{code}")


def _roles(label):
    # Already validated enums from the language report, not a title/flag parser.
    return set(label.get("title_roles", ())).union(label.get("flag_roles", ()))


def _advice_counts(advice, labels, kinds, details):
    _check(isinstance(advice, dict) and advice.keys() == kinds.keys())
    actions = details[
        "rust_advice_tracks"
    ]  # preserve original v1 series, even if empty
    for uid, row in advice.items():
        item = row["advice"]
        action = item["action"]
        kind = kinds[uid]
        _check(action in ("keep", "review", "propose_exclusion"))
        _reason_counts(details, "reason", kind, row["reasons"], _POLICY_REASONS)
        roles = _roles(labels[uid])
        _check(
            action == "review"
            or (
                labels[uid]["state"] == "consistent"
                and roles <= {"full"}
                and "protected_role" not in row["reasons"]
            )
        )
        if action == "keep":
            _check(all(item[k] is None or isinstance(item[k], str) for k in _FIELDS))
        if action == "propose_exclusion":
            anchor = item["anchor_uid"]
            _check(
                kinds[uid] == kinds[anchor] == "subtitle"
                and advice[anchor]["advice"]["action"] == "keep"
            )
        actions[action] += 1
        _count(details, "action", f"{kind}:{action}")
        if "suggestions" in row:
            changes = row["suggestions"]
            _check(
                action != "propose_exclusion"
                and labels[uid]["state"] == "consistent"
                and isinstance(changes, dict)
                and changes
                and changes.keys() <= _FIELDS
                and all(isinstance(v, str) and v.strip() for v in changes.values())
            )
            if action == "keep":
                _check(all(item[k] is None or item[k] == v for k, v in changes.items()))
        else:
            changes = item if action == "keep" else {}
        if changes.get("name") or item.get("name"):
            _check(
                not roles
                and not {"protected_role", "name_collision"}.intersection(
                    row["reasons"]
                )
            )
        if changes.get("name"):
            _count(details, "action", f"{kind}:rename")
        if changes.get("language") or changes.get("language_ietf"):
            _count(details, "action", f"{kind}:retag")


def _coverage_counts(report, source, decision, labels, kinds, details):
    """Validate the typed projection and joins, never derive presence or roles."""
    _source(report, source)
    result = report["result"]
    if result["status"] == "blocked":
        _check(
            result.keys() == {"status", "reason"}
            and result["reason"]
            in ("source_mismatch", "upstream_blocked", "incomplete_join")
        )
        details["rust_coverage_files"][result["reason"]] = 1
        return
    _check(
        decision["status"] == result["status"] == "advisory" and "reason" not in result
    )
    seen = set()

    def members(uids, kind, claimed, variant=None):
        _check(isinstance(uids, list))
        for uid in uids:
            _check(kinds.get(uid) == kind and uid not in claimed)
            claimed.add(uid)
            if variant is not None:
                base, _, region = variant.partition("-")
                label = labels[uid]
                _check(
                    label["state"] == "consistent"
                    and (base, region or None) == (label["language"], label["region"])
                )
        return len(uids)

    advice = decision["by_uid"]
    if "outside_profile_subtitle_reviews" in result:
        counts = result["outside_profile_subtitle_reviews"]
        _check(
            isinstance(counts, dict) and counts.keys() == {"language_only", "protected"}
        )
        _check(all(type(n) is int and n >= 0 for n in counts.values()))
        # Advisory rows were already validated and counted once per UID. No
        # second language or role classifier in the adapter.
        reviews = details.get("rust_action_tracks", {}).get("subtitle:review", 0)
        _check(0 < sum(counts.values()) <= reviews)
        for key, n in counts.items():
            _count(details, "outside_profile_subtitle_review", key, n)

    def plain_full(uid):
        return (
            _roles(labels[uid]) == {"full"}
            and "protected_role" not in advice[uid]["reasons"]
        )

    for kind in ("audio", "subtitle"):
        field = "unresolved_audio" if kind == "audio" else "unresolved_subtitles"
        _count(details, "coverage", field, members(result[field], kind, seen))
    ineligible = seen.copy()  # unresolved observations cannot be comparison members
    variants = result["by_declared_variant"]
    _check(isinstance(variants, dict) and {"es-ES", "es-419"} <= variants.keys())
    for variant, row in variants.items():
        _check(re.fullmatch(r"es-(?:[A-Z]{2}|[0-9]{3})", variant))
        # Do not pool non-observations across different country declarations.
        fixed = variant in ("es-ES", "es-419")
        bucket = variant if fixed else "es_other_declared"
        for field in ("special_subtitles", "unknown_role_subtitles"):
            n = members(row[field], "subtitle", seen, variant)
            if field == "unknown_role_subtitles":
                _check(
                    all(
                        not _roles(labels[uid])
                        and "protected_role" not in advice[uid]["reasons"]
                        for uid in row[field]
                    )
                )
            ineligible.update(row[field])
            _count(details, "coverage", f"{bucket}:{field}", n)
        for field in _PRESENCE:
            obs = row[field]
            audio = field == "audio"
            n = members(obs["uids"], "audio" if audio else "subtitle", seen, variant)
            if field == "full_subtitles":
                _check(all(plain_full(uid) for uid in obs["uids"]))
            elif field == "forced_subtitles":
                _check(all(_roles(labels[uid]) == {"forced"} for uid in obs["uids"]))
                ineligible.update(obs["uids"])
            state = obs["state"]
            _check(
                state in ("observed", "not_observed", "indeterminate")
                and (state == "observed") == bool(n)
            )
            if state == "not_observed":
                _check(
                    not (
                        result["unresolved_audio"]
                        if audio
                        else result["unresolved_subtitles"]
                        or row["special_subtitles"]
                        or row["unknown_role_subtitles"]
                    )
                )
            _count(details, "coverage", f"{bucket}:{field}", n)
            if fixed:
                details["rust_coverage_files"][f"{bucket}:{field}:{state}"] = 1
    # The Spanish projection may omit only rows labelled consistently as a
    # different language. Check table coverage, not the underlying metadata.
    for uid in labels.keys() - seen:
        row = labels[uid]
        _check(
            row["state"] == "consistent" and row["language"] and row["language"] != "es"
        )
    groups = result["review_groups"]
    _check(isinstance(groups, list))
    grouped, group_keys = set(), set()
    for group in groups:
        kind, base = group["kind"], group["language"]
        _check(kind in ("audio", "full_subtitle") and re.fullmatch(r"[a-z]{2,3}", base))
        _check((kind, base) not in group_keys)
        group_keys.add((kind, base))
        n = 0
        for variant, uids in group["by_variant"].items():
            _check(
                re.fullmatch(base + r"(?:-(?:[A-Z]{2}|[0-9]{3}))?", variant) and uids
            )
            n += members(
                uids, "audio" if kind == "audio" else "subtitle", grouped, variant
            )
            for uid in uids:
                row = advice[uid]
                _check(
                    uid not in ineligible
                    and (
                        row["advice"]["action"] == "keep"
                        or (
                            row["advice"]["action"] == "review"
                            and row["reasons"] == ["name_collision"]
                        )
                    )
                )
                _check(
                    plain_full(uid)
                    if kind == "full_subtitle"
                    else _roles(labels[uid]) <= {"full"}
                    and "protected_role" not in row["reasons"]
                )
        _check(n >= 2)
        details["rust_review_groups"][kind] += 1
        _count(details, "group_member", kind, n)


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
        and "probe_blocker" not in wire
        and "source" not in wire
    )
    if rc == 5:
        _check(raw.endswith(b"\n") and wire["ok"] is False and "result" not in wire)
        error = wire["error"]
        _check(isinstance(error["message"], str) and error["message"].strip())
        if "probe_blocker" in error:
            _check(
                error["code"] == "media_failed"
                and error["probe_blocker"] == "mp3_header_missing"
            )
            _source(error, source)
            return "rust_blocked", {
                "rust_probe_blocker_files": {"mp3_header_missing": 1}
            }
        _check("source" not in error)
        # Tool budgets, not the adapter's own pipe limits/deadline. These are
        # retryable failures, not observations; never forward a free-text code.
        if error["code"] in ("media_limit", "media_timeout"):
            raise Failure(error["code"])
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
        _source(report, source)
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
    details = defaultdict(Counter)
    kinds = _inventory_kinds(inv, blocked, details)
    labels = lang["by_uid"]
    _check(isinstance(labels, dict) and labels.keys() == kinds.keys())
    for uid, row in labels.items():
        kind = kinds[uid]
        _check(row["state"] in ("consistent", "uncertain", "conflict"))
        _reason_counts(
            details, "language_reason", kind, row["reasons"], _LANGUAGE_REASONS
        )
        for origin in ("title_roles", "flag_roles"):
            roles = row.get(origin, [])
            _check(_strings(roles) and set(roles) <= _ROLES)
            for role in set(roles):
                _count(details, "role", f"{kind}:{origin}:{role}")
    if blocked:
        # Policy already propagates the lower layers; never sum all three.
        for b in decision["blockers"]:
            _count(details, "blocker", b["code"], unit="rows")
    else:
        _advice_counts(decision["by_uid"], labels, kinds, details)
    if "coverage" in result:
        _coverage_counts(result["coverage"], source, decision, labels, kinds, details)
    if "probe_blocker" in result:
        _check(blocked and result["probe_blocker"] == "unknown_stream_codec")
        details["rust_probe_blocker_files"]["unknown_stream_codec"] = 1
    return "rust_blocked" if blocked else "rust_advisory", dict(details)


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
            try:
                return _summary(rc, raw, resolved, source, content)
            finally:
                stable()  # do not attribute a typed error to a changed input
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
