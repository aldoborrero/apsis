"""Linux companion sweep; never imported or started by Unmanic."""

import argparse
import fcntl
import hashlib
import json
import os
import re
import shutil
import sqlite3
import stat
import sys
import time
from collections import Counter, defaultdict
from contextlib import closing, contextmanager
from pathlib import Path

HERE = Path(__file__).resolve().parent
if (HERE / "site-packages").is_dir():
    sys.path.insert(0, str(HERE / "site-packages"))

from _engine import ugiat  # noqa: E402
from _engine.inventory import OutOfScope, ProbeBlocked, inventory_file  # noqa: E402
from _engine.ugiat_report import evidence_report  # noqa: E402

DB = "shadow.sqlite3"
CLASSES = {"movies": "movie", "shows": "tv"}


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def version(cfg, ffprobe):
    code = [
        hashlib.sha256(p.read_bytes()).hexdigest()
        for p in [Path(__file__), *sorted((HERE / "_engine").glob("*.py"))]
    ]
    tools = []
    for binary in (ffprobe, "mkvmerge"):
        resolved = shutil.which(binary)
        tools.append(
            (binary, resolved, ugiat.identity(os.stat(resolved)) if resolved else None)
        )
    observers = {
        p.normalization.apsis_cli for p in cfg.profiles.values()
        if p.normalization.mode == "shadow" and p.normalization.apsis_cli
    }
    for binary in sorted(observers):
        try:
            signature = ugiat.identity(os.stat(binary))
        except OSError:
            signature = None  # The observation will fail; errors are never cache hits.
        tools.append((binary, signature))
    return digest([cfg.model_dump(mode="json"), code, tools])


def evidence_index(config):
    """One snapshot per cache per sweep. Retain neither filenames nor key material."""
    if not config:
        return None, {}
    entries = {}
    key = Path(config.key_file)
    try:
        with ugiat.private_directory(key.parent) as parent:
            key_state = ugiat.identity(
                os.stat(key.name, dir_fd=parent, follow_symlinks=False)
            )
        with ugiat.private_directory(config.cache_dir) as parent:
            directory = os.open(".", os.O_RDONLY | os.O_DIRECTORY, dir_fd=parent)
            try:
                with os.scandir(directory) as files:
                    for entry in files:
                        if re.fullmatch(r"[0-9a-f]{64}\.json", entry.name):
                            if len(entries) >= 65536:
                                raise ValueError("cache_index_limit")
                            entries[digest(entry.name)] = ugiat.identity(
                                entry.stat(follow_symlinks=False)
                            )
            finally:
                os.close(directory)
        return key_state, entries
    except (OSError, ugiat.Failure):
        # Never reuse a previous observation when the dependency state is unknown.
        return ["unavailable", time.time_ns()], {}


def fingerprint(source, revision, index, refs):
    key_state, entries = index
    return digest(
        [source, revision, key_state, [(ref, entries.get(ref)) for ref in refs]]
    )


def compact(report, appendix):
    details = {}
    for field in ("reasons", "blockers", "warnings"):
        details[field] = Counter(code.split(":", 1)[0] for code in report[field])
    signals = Counter()
    if appendix:
        signals[appendix["status"]] += 1
        if "reason" in appendix:
            signals[appendix["reason"]] += 1
        for item in appendix.get("tracks", []):
            signals[item["reason"]] += 1
            if item.get("prediction"):
                signals[item["prediction"]] += 1
            if item.get("contradictions"):
                signals["contradiction"] += 1
        for pair in appendix.get("title_comparisons", []):
            signals["title_" + pair["concordance"]] += 1
        if appendix.get("mapping_scope") == "subtitle_only":
            signals["subtitle_only"] += 1
    details["ugiat"] = signals
    return details


def analyze(
    path,
    directory,
    source,
    ffprobe,
    profile,
    content,
    refs,
    *,
    compare=False,
    show=False,
):
    if profile.normalization.apsis_cli is not None:
        from _engine.apsis import inspect_media

        return inspect_media(
            profile.normalization.apsis_cli, content, path, expected=source
        )

    from _engine.normalization import plan_normalization

    # Do not change any profile held by the config loader or legacy hooks.
    policy = profile.normalization.model_copy(
        update={"mode": "dry_run", "content_class": content}
    )
    preview = profile.model_copy(update={"normalization": policy})
    fd = os.open(
        path.name, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=directory
    )
    try:
        if ugiat.identity(os.fstat(fd)) != source:
            raise ugiat.Failure("source_changed")
        try:
            inventory = inventory_file(path, ffprobe, source_fd=fd)
        except (OutOfScope, ProbeBlocked) as exc:
            if (
                ugiat.source_identity(path) != source
                or ugiat.identity(os.fstat(fd)) != source
            ):
                raise ugiat.Failure("source_changed") from None
            if isinstance(exc, ProbeBlocked):
                return "blocked", {"blockers": {str(exc): 1}}
            raise
        if inventory["source_identity"] != source:
            raise ugiat.Failure("source_changed")
        report = plan_normalization(inventory, preview)
        appendix = None
        if policy.ugiat:
            appendix = evidence_report(
                path,
                inventory,
                report,
                policy.ugiat,
                on_lookup=lambda name: refs.append(digest(name)),
            )
        if (
            ugiat.source_identity(path) != source
            or ugiat.identity(os.fstat(fd)) != source
        ):
            raise ugiat.Failure("source_changed")
        details = compact(report, appendix)
        if compare:
            from _engine.policy_report import compare_policy, policy_counts

            comparison = compare_policy(path, inventory, preview, report, appendix)
            details.update(policy_counts(comparison))
            if show:
                print(
                    json.dumps(
                        {"file": str(path), "comparison": comparison},
                        ensure_ascii=False,
                    )
                )
        return report["classification"], details
    finally:
        os.close(fd)


@contextmanager
def database(directory, write):
    # The service owns this dedicated, local 0700 directory. Lock the directory
    # across the entire traversal, not just individual SQLite transactions.
    with ugiat.private_directory(directory) as parent:
        lock = os.open(".", os.O_RDONLY | os.O_DIRECTORY, dir_fd=parent)
        try:
            st = os.fstat(lock)
            if st.st_uid != os.geteuid() or stat.S_IMODE(st.st_mode) != 0o700:
                raise ugiat.Failure("unsafe_state_directory")
            active = False
            try:
                fcntl.flock(
                    lock, (fcntl.LOCK_EX if write else fcntl.LOCK_SH) | fcntl.LOCK_NB
                )
            except BlockingIOError:
                if write:
                    raise ugiat.Failure("writer_active") from None
                active = True
            if not write and not active:
                # Status is observational; don't keep a starting writer out.
                fcntl.flock(lock, fcntl.LOCK_UN)
            for name in os.listdir(lock):
                try:
                    file = os.stat(name, dir_fd=lock, follow_symlinks=False)
                except FileNotFoundError:
                    if not write and name == DB + "-journal":
                        continue  # Concurrent per-file commit.
                    raise
                if (
                    name not in (DB, DB + "-journal")
                    or not stat.S_ISREG(file.st_mode)
                    or file.st_nlink != 1
                    or file.st_uid != os.geteuid()
                    or file.st_mode & 0o077
                ):
                    raise ugiat.Failure("unsafe_state_file")
            uri = f"file:/proc/self/fd/{lock}/{DB}?mode=" + ("rwc" if write else "ro")
            with closing(sqlite3.connect(uri, uri=True, timeout=3)) as db:
                db.execute("PRAGMA temp_store=MEMORY")
                if write:
                    db.execute("PRAGMA journal_mode=DELETE")
                    size = db.execute("PRAGMA page_size").fetchone()[0]
                    db.execute(f"PRAGMA max_page_count={128 * 1024 * 1024 // size}")
                    db.executescript("""
                        CREATE TABLE IF NOT EXISTS files (
                            path_id TEXT PRIMARY KEY, library TEXT, profile TEXT, content TEXT,
                            fingerprint TEXT, refs TEXT, classification TEXT, details TEXT,
                            updated INTEGER) WITHOUT ROWID;
                        CREATE TABLE IF NOT EXISTS progress (id INTEGER PRIMARY KEY, data TEXT);
                    """)
                yield db, active
        finally:
            os.close(lock)


def summary(db, active):
    progress = db.execute("SELECT data FROM progress WHERE id=1").fetchone()
    libraries = defaultdict(lambda: defaultdict(Counter))
    for name, result, raw in db.execute(
        "SELECT library,classification,details FROM files"
    ):
        lib = libraries[name]
        lib["classification"][result] += 1
        for field, counts in json.loads(raw).items():
            lib[field].update(counts)
    return {
        "writer_active": active,
        "progress": json.loads(progress[0]) if progress else {},
        "last_known": libraries,
    }


def checkpoint(db, progress):
    progress["updated"] = int(time.time())
    db.execute("INSERT OR REPLACE INTO progress VALUES(1,?)", (json.dumps(progress),))
    db.commit()


def walk(cfg, lib, progress):
    from _engine.config import library_for_path

    root = Path(lib.path)
    policy = cfg.profiles[lib.profile].normalization
    if library_for_path(cfg, str(root)) is not lib or "mkv" not in {
        e.lower().lstrip(".") for e in lib.extensions
    }:
        return

    def failed(_):
        progress["walk_errors"] += 1

    try:
        if root.resolve(strict=True) != root or not root.is_dir():
            raise OSError("unsafe library root")
        for folder, dirs, names, fd in os.fwalk(
            root, topdown=True, follow_symlinks=False, onerror=failed
        ):
            parent = Path(folder)
            dirs[:] = sorted(
                d
                for d in dirs
                if not d.startswith(".")
                and library_for_path(cfg, str(parent / d)) is lib
                and (
                    policy.content_class != "by_subdir"
                    or parent != root
                    or d in CLASSES
                )
            )
            for name in sorted(names):
                if name.startswith(".") or not name.lower().endswith(".mkv"):
                    continue
                path = parent / name
                if library_for_path(cfg, str(path)) is not lib:
                    continue
                content = policy.content_class
                if content == "by_subdir":
                    if parent == root:
                        continue
                    content = CLASSES[path.relative_to(root).parts[0]]
                try:
                    st = os.stat(name, dir_fd=fd, follow_symlinks=False)
                except OSError as exc:
                    failed(exc)
                    continue
                if stat.S_ISREG(st.st_mode):
                    yield path, fd, ugiat.identity(st), content
    except OSError as exc:
        failed(exc)


def sweep(db, cfg, options):
    revision = version(cfg, options.ffprobe)
    audit = {}
    if options.compare_policy:
        revision = digest([revision, "compare-policy-v1"])
        audit = {"compare": True, "show": options.show_tracks}
    progress = dict(
        state="running",
        started=int(time.time()),
        seen=0,
        attempted=0,
        skipped=0,
        errors=0,
        walk_errors=0,
    )
    checkpoint(db, progress)
    indexes = {}
    for lib in cfg.libraries:
        profile = cfg.profiles[lib.profile]
        policy = profile.normalization
        if policy.mode != "shadow":
            continue
        progress["library"] = lib.name
        checkpoint(db, progress)
        key = (policy.ugiat.cache_dir, policy.ugiat.key_file) if policy.ugiat else None
        if key not in indexes:
            indexes[key] = evidence_index(policy.ugiat)
        index = indexes[key]
        for path, directory, source, content in walk(cfg, lib, progress):
            progress["seen"] += 1
            path_id = hashlib.sha256(os.fsencode(path)).hexdigest()
            previous = db.execute(
                "SELECT fingerprint,refs FROM files WHERE path_id=? AND classification!='error'",
                (path_id,),
            ).fetchone()
            if (
                not options.refresh
                and previous
                and previous[0]
                == fingerprint(source, revision, index, json.loads(previous[1]))
            ):
                progress["skipped"] += 1
                if progress["seen"] % 100 == 0:
                    checkpoint(db, progress)
                continue
            progress["attempted"] += 1
            refs = []
            try:
                result, details = analyze(
                    path,
                    directory,
                    source,
                    options.ffprobe,
                    profile,
                    content,
                    refs,
                    **audit,
                )
            except OutOfScope:
                result, details = "out_of_scope", {}
            except Exception as exc:
                code = (
                    str(exc) if isinstance(exc, ugiat.Failure) else type(exc).__name__
                )
                result, details = "error", {"errors": {code: 1}}
                progress["errors"] += 1
            db.execute(
                "INSERT OR REPLACE INTO files VALUES (?,?,?,?,?,?,?,?,?)",
                (
                    path_id,
                    lib.name,
                    lib.profile,
                    content,
                    fingerprint(source, revision, index, refs),
                    json.dumps(refs),
                    result,
                    json.dumps(details),
                    int(time.time()),
                ),
            )
            checkpoint(db, progress)
            if options.limit and progress["attempted"] >= options.limit:
                progress["state"] = "limited"
                checkpoint(db, progress)
                return progress
    progress["state"] = "finished"
    checkpoint(db, progress)
    return progress


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run")
    status = commands.add_parser("status")
    for command in (run, status):
        command.add_argument("--state-dir", required=True, type=Path)
    run.add_argument(
        "--config",
        type=Path,
        default=os.environ.get("PYFLOWS_UNMANIC_CONFIG") or HERE / "config.yaml",
    )
    run.add_argument(
        "--ffprobe",
        default=os.environ.get("PYFLOWS_FFPROBE", "/usr/lib/jellyfin-ffmpeg/ffprobe"),
    )
    run.add_argument("--limit", type=int)
    run.add_argument("--refresh", action="store_true")
    run.add_argument(
        "--compare-policy",
        action="store_true",
        help="compare track proposals to the legacy plan (no media writes)",
    )
    run.add_argument(
        "--show-tracks",
        action="store_true",
        help="print private per-file JSON lines for attempted files; requires --compare-policy and --limit",
    )
    opts = parser.parse_args(argv)
    if (
        opts.command == "run"
        and opts.show_tracks
        and not (opts.compare_policy and opts.limit)
    ):
        parser.error("--show-tracks requires --compare-policy and --limit")
    write = opts.command == "run"
    old_mask = os.umask(0o077)
    try:
        if write:
            from _engine.config import load_config

            cfg = load_config(opts.config)
            if opts.limit is not None and opts.limit < 1:
                raise ugiat.Failure("invalid_limit")
            if opts.compare_policy and any(
                cfg.profiles[lib.profile].normalization.mode == "shadow"
                and cfg.profiles[lib.profile].normalization.apsis_cli
                for lib in cfg.libraries
            ):
                raise ugiat.Failure("compare_policy_requires_python")
            for profile in cfg.profiles.values():
                evidence = profile.normalization.ugiat
                if evidence and (
                    opts.state_dir.is_relative_to(evidence.cache_dir)
                    or opts.state_dir == Path(evidence.key_file).parent
                ):
                    raise ugiat.Failure("state_overlaps_evidence")
            for lib in cfg.libraries:
                root = Path(lib.path)
                if (
                    not root.is_absolute()
                    or root == Path("/")
                    or ".." in root.parts
                    or str(root) != lib.path.rstrip("/")
                    or opts.state_dir.is_relative_to(root)
                    or opts.state_dir.is_relative_to(root.resolve())
                ):
                    raise ugiat.Failure("unsafe_library_or_state_path")
                if any(part.startswith(".") for part in root.parts):
                    raise ugiat.Failure("hidden_library_root")
        with database(opts.state_dir, write) as (db, active):
            if write:
                progress = sweep(db, cfg, opts)
            print(json.dumps(summary(db, active), sort_keys=True))
            return int(write and (progress["errors"] + progress["walk_errors"] > 0))
    except Exception as exc:
        print(
            str(exc) if isinstance(exc, ugiat.Failure) else type(exc).__name__,
            file=sys.stderr,
        )
        return 2
    finally:
        os.umask(old_mask)


if __name__ == "__main__":
    sys.exit(main())
