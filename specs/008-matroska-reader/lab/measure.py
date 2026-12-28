"""Measure the pinned PR #9 physical reader, without accessing a media library."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import resource
import shutil
import statistics
import subprocess
import tempfile

LAB = Path(__file__).resolve().parent
ROOT = LAB.parents[2]
REF = "e66544d2f4790b91624320c335f74debb7cbf87c"
MODULE = "crates/engine/src/media/validation"
MIB = 1 << 20


def run(*args):
    return subprocess.check_output(args, cwd=ROOT, timeout=60)


def source(name):
    return run("git", "show", f"{REF}:{MODULE}{name}.rs").decode()


def build_engine(tmp):
    # Use the caller's locked release build; do not silently fetch dependencies.
    output = run(
        "cargo",
        "build",
        "--offline",
        "--locked",
        "--release",
        "-p",
        "apsis-engine",
        "--message-format=json",
        "-j4",
    )
    artifacts = [json.loads(line) for line in output.splitlines()]
    (lib,) = [
        Path(f)
        for a in artifacts
        if a.get("target", {}).get("name") == "apsis_engine"
        for f in a.get("filenames", [])
        if f.endswith(".rlib")
    ]
    # Do not assume Cargo uses a single target/release/deps directory.
    deps = sorted({Path(f).parent for a in artifacts for f in a.get("filenames", [])})
    tmp.mkdir()
    run(
        "rustc",
        "--edition=2024",
        "-O",
        "--cfg",
        "engine",
        "--extern",
        f"apsis_engine={lib}",
        *(f"-Ldependency={directory}" for directory in deps),
        LAB / "observe.rs",
        "-o",
        tmp / "timing",
    )
    (tmp / "counts").symlink_to("timing")


def build(tmp, variant):
    if variant == "engine":
        return build_engine(tmp)
    # The validation module also imports unrelated edit & preservation logic.
    # Take only the identity guard and error types; use the actual reader files.
    src = source("")
    parent = """use std::{fs::File, os::unix::fs::MetadataExt};
use super::model::SourceIdentity;
mod ebml;
mod range;
pub mod physical;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
"""
    parent += src[src.index("pub enum NotProven") : src.index("type Edits")]
    parent += (
        "#[derive(Clone, Copy)]\n"
        + src[
            src.index("pub(super) enum Side") : src.index("// Not a runtime setting.")
        ]
    )
    modules = tmp / "media/validation"
    modules.mkdir(parents=True)
    shutil.copyfile(LAB / "observe.rs", tmp / "observe.rs")
    for name in ("ebml", "range", "physical"):
        (modules / f"{name}.rs").write_text(source("/" + name))
    flags = []
    if variant != "reference":
        parent = parent.replace(
            "    Limit,",
            "    Limit, TotalLimit, ClusterLimit, MetadataLimit, HeaderByteLimit,",
        )
        parent += "\nmod segment;\n"
        shutil.copyfile(LAB / "segment.rs", modules / "segment.rs")
        ebml = modules / "ebml.rs"
        ebml.write_text(
            ebml.read_text().replace("fn vint_width(", "pub(super) fn vint_width(")
        )
        physical = modules / "physical.rs"
        text = physical.read_text()
        text = (
            text[: text.index("fn tracks_element(")]
            + "use super::segment::tracks_element;\n\n"
            + text[text.index("/// Exact Matroska addressing") :]
        )
        physical.write_text(
            text.replace(
                "CLUSTER, CRC, ENTRY, Elem, IETF, INFO, ISO, NAME, SEEK_HEAD, TRACKS,",
                "CRC, ENTRY, Elem, IETF, ISO, NAME,",
            )
        )
        if variant == "stream":
            flags = ["--cfg", "split_reads"]
    modules.with_suffix(".rs").write_text(parent)
    for mode in ("timing", "counts"):
        if mode == "counts":
            path = modules / "range.rs"
            raw = path.read_text()
            hook = "let buf = &mut buf[..n];"
            if raw.count(hook) != 1:
                raise RuntimeError("unexpected read boundary")
            path.write_text(
                raw.replace(hook, hook + "\n        crate::count(self.start, n);")
            )
        run(
            "rustc",
            "--edition=2024",
            "-O",
            *flags,
            tmp / "observe.rs",
            "-o",
            tmp / mode,
        )


def element(tag, payload):
    assert len(payload) < 127
    return bytes.fromhex(tag) + bytes([128 + len(payload)]) + payload


def size(n):
    assert 0 <= n < (1 << 56) - 1
    return ((1 << 56) | n).to_bytes(8, "big")


HEADER = element("1a45dfa3", element("4282", b"matroska"))
INFO = element("1549a966", b"")
TRACKS = element("1654ae6b", element("ae", bytes.fromhex("d7810173c58101838102")))


def fixture(path, count, stride, suffix=b""):
    # Count Info, Tracks and trailing Void. All files have the same logical
    # length. Payloads are sparse holes; only the outer envelopes are tested.
    body = INFO + TRACKS
    clusters = count - 3
    total = 256 * MIB + 4096
    padding = total - len(body) - clusters * stride - len(suffix) - 9
    with path.open("xb") as f:
        f.write(HEADER + bytes.fromhex("18538067") + size(total) + body)
        for _ in range(clusters):
            f.write(bytes.fromhex("1f43b675") + size(stride - 12))
            f.seek(stride - 12, 1)
        f.write(b"\xec" + size(padding))
        f.seek(padding, 1)
        f.write(suffix)
        f.truncate()
        f.flush()
        os.fsync(f.fileno())


def observe(binary, path, stale=False):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    metrics, raw = run(binary, path, *(["stale"] if stale else [])).split(b"\n", 1)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    values = list(map(int, metrics.split()))
    # One fresh, serial child; includes startup and result formatting.
    values.insert(
        1,
        round(
            1e9 * (after.ru_utime - before.ru_utime + after.ru_stime - before.ru_stime)
        ),
    )
    return values, raw.split()[0].decode(), hashlib.sha256(raw).hexdigest()


def calls(tmp, path):
    trace = tmp / "trace"
    run(
        "strace",
        "-qq",
        "-e",
        "trace=pread64",
        "-P",
        path,
        "-o",
        trace,
        tmp / "timing",
        path,
    )
    return sum(line.startswith("pread64(") for line in trace.read_text().splitlines())


VARIANTS = ("reference", "stream", "grouped", "engine")


def measure(tmp, name, path, trials, expected):
    stale = name == "stale"
    rows = {}
    for variant in VARIANTS:
        build_dir = tmp / variant
        values, status, digest = observe(build_dir / "counts", path, stale)
        wanted = "ok" if name == "above" and variant != "reference" else expected
        assert status == wanted, (variant, name, status, wanted)
        row = dict(
            case=name,
            variant=variant,
            status=status,
            digest=digest,
            calls=values[3],
            bytes=values[4],
            jumps=values[5],
        )
        if variant == "engine" and status != "ok":
            # Never expose partial product stats on refusal.
            row.update(calls=None, bytes=None, jumps=None)
        if not stale:
            row["pread64"] = calls(build_dir, path)
            if row["calls"] is not None:
                assert row["pread64"] == row["calls"], row
        rows[variant] = row
    if name != "above":
        assert len({row["digest"] for row in rows.values()}) == 1, rows
    if expected == "ok":
        assert len({row["bytes"] for row in rows.values()}) == 1, rows
    for cache in ("evict_hint", "warm"):
        samples = {key: [] for key in VARIANTS}
        for trial in range(trials):
            offset = trial % len(VARIANTS)
            for variant in VARIANTS[offset:] + VARIANTS[:offset]:
                if cache == "evict_hint":
                    with path.open("rb") as f:
                        os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
                metrics, status, digest = observe(tmp / variant / "timing", path, stale)
                if (status, digest) != (
                    rows[variant]["status"],
                    rows[variant]["digest"],
                ):
                    raise RuntimeError(f"{name}: inconsistent evidence")
                samples[variant].append([*metrics[:3], metrics[6]])
        for key, series in samples.items():
            rows[key][cache] = dict(
                zip(
                    ("wall_ns", "process_cpu_ns", "peak_kib", "storage_bytes"),
                    map(statistics.median, zip(*series)),
                )
            )
            rows[key][cache]["samples"] = series
    for row in rows.values():
        print(json.dumps(row), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trials", type=int, default=7, choices=range(3, 32, 2))
    parser.add_argument(
        "--spread-only",
        action="store_true",
        help="repeat the spaced-cluster comparison in isolation",
    )
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("run Python without -O")
    with tempfile.TemporaryDirectory(prefix="apsis-reader-") as d:
        tmp = Path(d)
        for variant in VARIANTS:
            build(tmp / variant, variant)
        print(
            json.dumps(
                dict(
                    reference=REF,
                    trials=args.trials,
                    os=platform.platform(),
                    compiler=run("rustc", "--version").decode().strip(),
                    filesystem=run("stat", "-f", "-c", "%T", tmp).decode().strip(),
                )
            )
        )
        for name, count, stride, suffix, expected in [
            ("dense16", 19, 64, b"", "ok"),
            ("dense256", 259, 64, b"", "ok"),
            ("page256", 259, 4096, b"", "ok"),
            ("gap256", 259, 65536, b"", "ok"),
            ("spread256", 259, MIB, b"", "ok"),
            ("below", 4095, 64, b"", "ok"),
            ("at", 4096, 64, b"", "ok"),
            ("above", 4097, 64, b"", "Limit"),
            ("late_tracks", 4095, 64, TRACKS, "UnsupportedLayout"),
            ("late_info", 4095, 64, INFO, "UnsupportedLayout"),
            ("overrun", 259, 64, bytes.fromhex("1f43b67581"), "UnsupportedLayout"),
            ("stale", 259, 64, b"", "SourceMismatch"),
        ]:
            if args.spread_only and name != "spread256":
                continue
            path = tmp / name
            fixture(path, count, stride, suffix)
            measure(tmp, name, path, args.trials, expected)
            path.unlink()


if __name__ == "__main__":
    main()
