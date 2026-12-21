"""Private hook doubles only. No Unmanic installation, queue, or writer."""

import builtins
import copy
import hashlib
import importlib
import json
import logging
import os
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))
lab = importlib.import_module("integrations.unmanic.policy_lab")
transport = importlib.import_module("integrations.unmanic._engine._apsis_transport")
report = importlib.import_module("integrations.unmanic._engine._policy_report_v1")

REV = "1" * 64
UID = "18446744073709551615"


def compact(value):
    return json.dumps(value, separators=(",", ":")).encode() + b"\n"


@pytest.fixture
def example(tmp_path):
    root = tmp_path / "private"
    root.mkdir(mode=0o700)
    media = root / "-private file ;.mkv"
    media.write_bytes(b"synthetic")
    cfg = tmp_path / "policy.toml"
    cfg.write_text("# synthetic")
    binary = tmp_path / "fake"
    binary.write_text("unused")
    binary.chmod(0o700)
    settings = {
        "mode": "dry_run",
        "config": str(cfg),
        "binary": str(binary),
        "revision": REV,
        "libraries": [{"id": "movies", "root": str(root)}],
    }
    r = {
        "plan_version": 1,
        "revision": REV,
        "library": "movies",
        "profile": "base",
        "status": "review",
        "source": lab._source_id(lab._stamp(media.stat())),
        "operation": "transcode",
        "capability": "unverified",
        "preservation": "retain_all_except_explicit_changes",
        "blocker": None,
        "origins": dict.fromkeys(report._ORIGINS),
        "reasons": [
            {
                "scope": "video",
                "uid": UID,
                "field": "video",
                "reason": "codec_outside_preference",
            }
        ],
        "reviews": [
            {
                "scope": "file",
                "uid": None,
                "field": "preservation",
                "reason": "output_preservation_unproven",
            }
        ],
    }
    return (
        settings,
        media,
        {"schema_version": 1, "command": "policy", "ok": True, "result": r},
    )


def hook(settings, media, worker, **updates):
    data = {
        "path": str(media),
        "original_file_path": str(media),
        "file_in": str(media),
        "file_out": "PRIVATE_OUTPUT",
        "exec_command": ["other plugin"],
        "file_move": True,
        "add_file_to_pending_tasks": True,
        "repeat": True,
    }
    data.update(updates)
    before = copy.deepcopy(data)
    hooks = lab.PolicyLab(settings)
    call = hooks.on_worker_process if worker else hooks.on_library_management_file_test
    assert call(data) is data and data == before


@pytest.mark.parametrize("worker", [False, True])
@pytest.mark.parametrize(
    "status,op",
    [
        ("review", "transcode"),
        ("review", "remux"),
        ("review", None),
        ("assessed", "noop"),
        ("assessed", "metadata_only"),
        ("review", "metadata_only"),
        ("blocked", None),
    ],
)
def test_one_query_no_host_decisions(example, caplog, monkeypatch, worker, status, op):
    settings, media, wire = example
    r = wire["result"]
    r.update(status=status, operation=op)
    if status != "review":
        r["reviews"] = []
    if op is None:
        r["reasons"] = []
    if status == "blocked":
        r["blocker"] = {"code": "limit_exceeded", "limit": "tracks"}
    calls = []

    def capture(argv, **limits):
        calls.append(argv)
        assert limits == {"timeout": 65, "stdout": report.LIMIT + 128, "stderr": 65536}
        return 0, compact(wire)

    monkeypatch.setattr(transport, "_capture", capture)
    caplog.set_level(logging.INFO)
    before = media.read_bytes(), lab._stamp(media.stat()), list(media.parent.iterdir())
    hook(settings, media, worker)
    assert calls == [
        (
            settings["binary"],
            "policy",
            "plan",
            "--config",
            settings["config"],
            "--library",
            "movies",
            "--",
            str(media),
        )
    ]
    assert (
        media.read_bytes(),
        lab._stamp(media.stat()),
        list(media.parent.iterdir()),
    ) == before
    assert caplog.messages == [
        f"policy_lab hook={'worker' if worker else 'scan'} status={status} operation={op or 'none'} reasons={len(r['reasons'])} reviews={len(r['reviews'])}"
    ]


@pytest.mark.parametrize(
    "case",
    [
        "apply",
        "option",
        "relative",
        "unknown",
        "extra_root",
        "nested",
        "missing_orig",
        "different_input",
        "alias",
        "permissions",
        "bad_pin",
        "import",
        "uncanonical",
        "missing_config",
        "linked",
    ],
)
def test_no_query_for_unverified_input(example, case, caplog, monkeypatch, tmp_path):
    settings, media, _ = example
    updates = {}
    if case == "apply":
        settings["mode"] = "apply"
    if case == "option":
        settings["fallback"] = True
    if case == "relative":
        settings["binary"] = "apsis"
    if case == "unknown":
        settings["libraries"][0]["root"] += "-elsewhere"
    if case == "extra_root":
        settings["libraries"] *= 2
    if case == "nested":
        settings["libraries"].append({"root": str(tmp_path), "id": "kids"})
    if case == "missing_orig":
        updates["original_file_path"] = None
    if case == "different_input":
        updates["file_in"] = str(tmp_path / "private-staged.mkv")
    if case == "alias":
        alias = media.parent / "link"
        alias.symlink_to(media)
        media = alias
    if case == "permissions":
        media.parent.chmod(0o755)
    if case == "bad_pin":
        settings["revision"] = "guess"
    if case == "uncanonical":
        media = str(media.parent) + "/../private/" + media.name
    if case == "missing_config":
        settings["config"] += ".absent"
    if case == "linked":
        os.link(media, media.parent / "alias")
    if case == "import":
        original = builtins.__import__

        def deny(name, *args, **kwargs):
            if name == "_engine":
                raise ImportError("secret import error")
            return original(name, *args, **kwargs)

        monkeypatch.setattr(builtins, "__import__", deny)
    calls = []
    monkeypatch.setattr(transport, "_capture", lambda *a, **k: calls.append(a))
    caplog.set_level(logging.INFO)
    hook(settings, media, True, **updates)
    assert not calls and caplog.messages == [
        "policy_lab hook=worker status=abstained operation=none reasons=0 reviews=0"
    ]


@pytest.mark.parametrize(
    "case",
    [
        "duplicate",
        "version",
        "plan_version",
        "library",
        "revision",
        "source",
        "nan",
        "utf8",
        "trailing",
        "unknown",
        "blocked",
        "review",
        "operation",
        "capability",
        "preservation",
        "uid",
        "numeric_uid",
        "zero_uid",
        "over_uid",
        "file_uid",
        "origins",
        "extra",
        "rc",
        "oversized",
        "drift",
        "error",
        "duplicate_row",
    ],
)
def test_protocol_abstains_no_retry(example, monkeypatch, caplog, case):
    settings, media, wire = example
    r = wire["result"]
    if case == "version":
        wire["schema_version"] = True
    if case == "plan_version":
        r["plan_version"] = 1.0
    if case in ("library", "revision", "source", "capability", "preservation"):
        r[case] = "PRIVATE"
    if case == "unknown":
        r["status"] = "valid"
    if case == "blocked":
        r.update(status="blocked", operation=None, blocker={"code": "inventory"})
    if case == "review":
        r["reviews"] = []
    if case == "operation":
        r["operation"] = "noop"
    if case == "uid":
        r["reasons"][0]["uid"] = "01"
    if case == "numeric_uid":
        r["reasons"][0]["uid"] = 12
    if case == "zero_uid":
        r["reasons"][0]["uid"] = "0"
    if case == "over_uid":
        r["reasons"][0]["uid"] = str(2**64)
    if case == "file_uid":
        r["reviews"][0]["uid"] = "1"
    if case == "origins":
        r["origins"].pop("video")
    if case == "extra":
        r["argv"] = ["PRIVATE"]
    if case == "nan":
        wire["ok"] = float("nan")
    if case == "error":
        wire.update(ok=False, error={"message": "PRIVATE"})
    if case == "duplicate_row":
        r["reasons"] *= 2
    raw = compact(wire)
    if case == "duplicate":
        raw = raw.replace(b'"uid":', b'"uid":null,"uid":', 1)
    if case == "utf8":
        raw = b"\xff\n"
    if case == "trailing":
        raw += b"{}\n"
    if case == "oversized":
        raw = b" " * (report.LIMIT + 129) + raw
    n = 0

    def capture(*args, **kwargs):
        nonlocal n
        n += 1
        if case == "drift":
            # Inject a different post-call stat; never mutate the fixture.
            old = lab._stamp
            monkeypatch.setattr(lab, "_stamp", lambda st: (*old(st)[:-1], 0))
        return (5 if case == "rc" else 0), raw

    monkeypatch.setattr(transport, "_capture", capture)
    caplog.set_level(logging.INFO)
    hook(settings, media, False)
    assert n == 1 and caplog.messages == [
        "policy_lab hook=scan status=abstained operation=none reasons=0 reviews=0"
    ]


def test_pinned_settings_and_empty_host_decisions(example, monkeypatch, caplog):
    settings, media, wire = example
    hooks = lab.PolicyLab(settings)
    settings["revision"] = "0" * 64
    settings["libraries"][0]["id"] = "wrong"
    calls = []

    def capture(argv, **kwargs):
        calls.append(argv)
        return 0, compact(wire)

    monkeypatch.setattr(transport, "_capture", capture)
    caplog.set_level(logging.INFO)
    scan = {"path": str(media)}
    worker = {"file_in": str(media), "original_file_path": str(media)}
    before = scan.copy(), worker.copy()
    assert hooks.on_library_management_file_test(scan) is scan
    assert hooks.on_worker_process(worker) is worker
    assert (scan, worker) == before
    assert len(calls) == 2 and all(argv[-3] == "movies" for argv in calls)
    assert all(" status=review operation=transcode " in msg for msg in caplog.messages)


def test_fresh_entry_has_no_planner_or_plugin_imports():
    program = """
import sys
sys.path.insert(0, sys.argv[1])
from integrations.unmanic.policy_lab import PolicyLab
hook = PolicyLab(None)
assert hook.on_worker_process({}) == {}
assert hook.on_library_management_file_test({}) == {}
loaded = {n for n in sys.modules if n.startswith('integrations.unmanic.')}
assert loaded <= {'integrations.unmanic.policy_lab', 'integrations.unmanic._engine',
                  'integrations.unmanic._engine._policy_report_v1', 'integrations.unmanic._engine._apsis_transport'}
assert not any(n.split('.')[0] in ('_engine', 'plugin', 'pyflows', 'unmanic') for n in sys.modules)
"""
    subprocess.run(
        [sys.executable, "-ISB", "-c", program, str(ROOT)], check=True, timeout=5
    )


def test_timeout_reaps_children(example, monkeypatch, caplog, tmp_path):
    settings, media, _ = example
    binary = Path(settings["binary"])
    seen = tmp_path / "pids"
    binary.write_text(
        f"#!{sys.executable}\nimport os, subprocess, sys, time\n"
        "assert not os.getenv('LAB_SECRET')\n"
        "p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(20)'], start_new_session=True)\n"
        f"with open({str(seen)!r}, 'w') as f: print(os.getpid(), p.pid, file=f)\n"
        "time.sleep(20)\n"
    )
    monkeypatch.setenv("LAB_SECRET", "PRIVATE")
    monkeypatch.setattr(transport, "TIMEOUT", 1.5)
    caplog.set_level(logging.INFO)
    hook(settings, media, True)
    assert len(seen.read_text().split()) == 2
    assert all(not Path("/proc", pid).exists() for pid in seen.read_text().split())
    assert caplog.messages == [
        "policy_lab hook=worker status=abstained operation=none reasons=0 reviews=0"
    ]


def test_lab_real_policy_five_profiles(tmp_path, caplog):
    binary = os.environ.get("APSIS_TEST_CLI")
    if not binary:
        pytest.skip("requires a trusted absolute Linux CLI in an isolated CPU lab")
    root = tmp_path / "private"
    root.mkdir(mode=0o700)
    audio, sub, media = (root / name for name in ("audio.mkv", "sub.srt", "source.mkv"))
    subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=d=0.1",
            "-c:a",
            "flac",
            "-threads",
            "1",
            audio,
        ],
        check=True,
        timeout=15,
    )
    sub.write_text("1\n00:00:00,000 --> 00:00:00,100\nX\n")
    argv = ["mkvmerge", "-q", "-o", media, audio]
    for title in (
        "Director's notes",
        "Audio Description",
        "Comentarios",
        "Non-commentary",
        "Director's Commentary",
    ):
        argv.extend(["--language", "0:en", "--track-name", "0:" + title, sub])
    subprocess.run(argv, check=True, timeout=15)
    policy = ROOT / "examples/unmanic/apsis.toml"
    settings = {
        "mode": "dry_run",
        "binary": binary,
        "config": str(policy),
        "revision": "ee2492b8355920e8934c8bdbd16de86c5901b085957c496368d894af9e9a6e2b",
    }

    def state():
        return sorted(
            (p.name, lab._stamp(p.stat()), hashlib.sha256(p.read_bytes()).digest())
            for p in root.iterdir()
        )

    before = state()
    caplog.set_level(logging.INFO)
    for library in ("anime", "documentaries", "kids", "movies", "tv"):
        settings["libraries"] = [{"root": str(root), "id": library}]
        for worker in (False, True):
            caplog.clear()
            hook(settings, media, worker)
            assert (
                len(caplog.messages) == 1
                and " status=review operation=none " in caplog.messages[0]
            )
            assert int(caplog.messages[0].split("reviews=")[1]) > 0
    # The unmodified, trusted CLI rejects a bad config/ID; even a valid
    # response with a mismatched pin is never silently accepted or retried.
    bad = tmp_path / "private-invalid.toml"
    bad.write_text("!private-invalid!")
    for diff in (
        {"config": str(bad)},
        {"revision": "0" * 64},
        {"libraries": [{"root": str(root), "id": "missing"}]},
    ):
        caplog.clear()
        hook(settings | diff, media, True)
        assert caplog.messages == [
            "policy_lab hook=worker status=abstained operation=none reasons=0 reviews=0"
        ]
    assert state() == before
