"""Optional offline second pass over shadow references. Never imported by hooks."""

import argparse
import fcntl
import hashlib
import hmac
import json
import math
import os
import statistics
from collections import Counter, defaultdict
from pathlib import Path

import shadow_scan as shadow
import evaluate_ugiat as ev
from _engine import ugiat as u
from _engine.config import load_config

POLICY = "shadow-full-v1-256-3-80-75"


def classify(scores):
    if len(scores) >= 3:
        for label, values in [("es_ES", scores), ("es_LATAM", [1 - p for p in scores])]:
            if statistics.median(values) >= 0.8 and 4 * sum(
                p > 0.5 for p in values
            ) >= 3 * len(values):
                return label
    return "inconclusive"


def chunks(raw):
    words = ev.normalize(ev.dialogue(raw.decode("utf-8"), 0, 86400, full=True))
    n = len(words)
    u.require(n <= 100000, "token_limit")
    k = max(1, math.ceil(n / 256))
    return (
        [" ".join(words[n * j // k : n * (j + 1) // k]) for j in range(k)]
        if n >= 20
        else []
    )


def destination(directory, fast, raw):
    key = [POLICY, u.MODEL_SHA, fast.stem, hashlib.sha256(raw).hexdigest()]
    return directory / (shadow.digest(key) + ".json")


def read_hint(path, secret):
    raw = u.private_read(path, 4096)
    data = json.loads(raw)
    u.require(u.encode(data) == raw, "invalid_deep_entry")
    mac = data.pop("mac")
    u.require(
        hmac.compare_digest(mac, u.authenticated(data, secret)["mac"]),
        "invalid_deep_mac",
    )
    u.require(
        set(data) == {"policy", "key", "hint", "blocks"}
        and data["policy"] == POLICY
        and data["key"] == path.stem
        and 0 <= data["blocks"] <= 391
        and data["hint"] in (*u.LABELS, "inconclusive"),
        "invalid_deep_entry",
    )
    return data["hint"]


def targets(state, cfg, directory):
    # The report joins last-known path hashes only. Reprove every binding before extraction.
    summary = defaultdict(Counter)
    pending = defaultdict(dict)
    sources = {}
    with shadow.database(state, False) as (db, _):
        rows = db.execute("SELECT path_id,library,profile,refs FROM files").fetchall()
    for key, library, name, refs in rows:
        profile = cfg.profiles.get(name)
        if (
            not profile
            or profile.normalization.mode != "shadow"
            or not profile.normalization.ugiat
        ):
            continue
        config = profile.normalization.ugiat
        cache = Path(config.cache_dir)
        if cache not in sources:
            with u.private_directory(cache):
                index = {}
                for path in cache.glob("*.json"):
                    u.require(len(index) < 65536, "cache_limit")
                    index[shadow.digest(path.name)] = path
                sources[cache] = index
        secret = u.read_secret(config.key_file)
        counts = summary[library]
        for ref in json.loads(refs):
            fast = sources[cache].get(ref)
            if not fast:
                counts["missing_fast"] += 1
                continue
            raw = u.private_read(fast, 4096)
            spans = [
                (w["start_s"], w["duration_s"]) for w in json.loads(raw)["windows"]
            ]
            entry = u.decode(raw, fast.stem, spans, secret)
            label, _ = u.aggregate(entry["windows"])
            if label:
                counts["fast_" + label] += 1
                continue
            path = destination(directory, fast, raw)
            try:
                hint = read_hint(path, secret)
            except FileNotFoundError:
                pending[key][ref] = path
                counts["pending"] += 1
            else:
                counts["deep_" + hint] += 1
    return summary, pending


def process(path, parent, identity, config, wanted, model, model_identity, counts):
    secret = u.read_secret(config.key_file)
    fd = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
    with os.fdopen(fd, "rb"):

        def stable():
            u.require(
                u.identity(os.fstat(fd)) == identity == u.source_identity(path),
                "source_changed",
            )

        stable()
        inv = shadow.inventory_file(path, "ffprobe", source_fd=fd)
        spans, bindings = u.bindings(inv, path, config.window_seconds)
        selected = {}
        for i, binding in bindings.items():
            fast = u.cache_path(
                Path(config.cache_dir),
                identity,
                i,
                spans,
                config.window_seconds,
                binding,
            )
            target = wanted.get(shadow.digest(fast.name))
            if target is None:
                continue
            raw = u.private_read(fast, 4096)
            entry = u.decode(raw, fast.stem, spans, secret)
            u.require(
                not u.aggregate(entry["windows"])[0]
                and destination(target.parent, fast, raw) == target,
                "changed_fast",
            )
            selected[i] = target
        u.require(
            len(selected) == len(wanted) and 1 <= len(selected) <= 16, "changed_binding"
        )
        outputs = ev.extract(fd, list(selected), 0, 86400, full=True)
        stable()
        for target, raw in zip(selected.values(), outputs, strict=True):
            try:
                lines = chunks(raw)
            except (UnicodeError, u.Failure) as exc:
                counts["error_" + ev.error(exc)] += 1
                continue
            scores = (
                [p["es_ES"] for p in ev.predict(model, lines)]
                if len(lines) >= 3
                else []
            )
            u.require(u.identity(os.fstat(model)) == model_identity, "model_changed")
            stable()
            hint = classify(scores)
            ev.cache_write(
                target, {"hint": hint, "policy": POLICY, "blocks": len(lines)}, secret
            )
            u.require(read_hint(target, secret) == hint, "verification_failed")
            counts[hint] += 1


def sweep(cfg, pending, model, limit):
    counts = Counter(walk_errors=0)
    before = u.identity(os.fstat(model.fileno()))
    u.require(
        hashlib.file_digest(model, "sha256").hexdigest() == u.MODEL_SHA, "model_hash"
    )
    for lib in cfg.libraries:
        policy = cfg.profiles[lib.profile].normalization
        if policy.mode != "shadow" or not policy.ugiat:
            continue
        for path, parent, identity, _ in shadow.walk(cfg, lib, counts):
            wanted = pending.pop(hashlib.sha256(os.fsencode(path)).hexdigest(), None)
            if not wanted:
                continue
            counts["videos"] += 1
            try:
                process(
                    path,
                    parent,
                    identity,
                    policy.ugiat,
                    wanted,
                    model.fileno(),
                    before,
                    counts,
                )
            except (
                OSError,
                ValueError,
                u.Failure,
                ev.subprocess.SubprocessError,
            ) as exc:
                counts["error_" + ev.error(exc)] += 1
            if counts["videos"] % 20 == 0 or counts["videos"] == 1:
                print(json.dumps(counts), flush=True)
            if limit and counts["videos"] >= limit:
                return counts
    counts["not_found"] = len(pending)
    return counts


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["run", "status"])
    for name in ["config", "state-dir", "deep-dir"]:
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--model", type=Path)
    parser.add_argument("--limit", type=int)
    args = parser.parse_args()
    cfg = load_config(args.config)
    directory = args.deep_dir
    excluded = [args.state_dir, *(Path(lib.path).resolve() for lib in cfg.libraries)]
    for profile in cfg.profiles.values():
        if evidence := profile.normalization.ugiat:
            excluded.extend([Path(evidence.cache_dir), Path(evidence.key_file).parent])
    u.require(
        not any(
            directory.is_relative_to(p) or p.is_relative_to(directory) for p in excluded
        ),
        "unsafe_deep_directory",
    )
    with u.private_directory(directory) as parent:
        if args.action == "status":
            print(
                json.dumps(targets(args.state_dir, cfg, directory)[0], sort_keys=True)
            )
            return 0
        u.require(
            args.model and (args.limit is None or args.limit > 0), "invalid_arguments"
        )
        lock = os.open(".", os.O_RDONLY | os.O_DIRECTORY, dir_fd=parent)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            summary, pending = targets(args.state_dir, cfg, directory)
            print(
                json.dumps({"libraries": summary, "videos": len(pending)}), flush=True
            )
            with args.model.open("rb") as model:
                counts = sweep(cfg, pending, model, args.limit)
            print(json.dumps({"finished": counts}), flush=True)
            return int(
                any(
                    v
                    for k, v in counts.items()
                    if k.startswith("error_") or k in ("not_found", "walk_errors")
                )
            )
        finally:
            os.close(lock)


if __name__ == "__main__":
    raise SystemExit(main())
