"""Synthetic CPU-only contract, host-boundary and opt-in smoke tests."""

import builtins
import copy
import json
import logging
import os
import select
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path
from types import SimpleNamespace

import pytest
import yaml
from pydantic import ValidationError
from test_normalization import plugin, profile  # noqa: F401
from test_shadow import config, inputs, run

import shadow_scan as shadow
from _engine import apsis


def wire(path, content):
    st = path.stat()
    source = {
        "device": str(st.st_dev),
        "inode": str(st.st_ino),
        "size": str(st.st_size),
        "mtime_ns": str(st.st_mtime_ns),
        "ctime_ns": str(st.st_ctime_ns),
    }
    uid = "18446744073709551615"
    inv = {
        "source": source,
        "blockers": [],
        "mkvmerge": "{}",
        "ffprobe": "{}",
        "tracks": [
            {
                "uid": uid,
                "kind": "audio",
                "mkvmerge_id": 3,
                "mkvmerge": "{}",
                "mapping": {"status": "unique", "global_index": 7, "type_index": 0},
            }
        ],
        "streams": [{"global_index": 7, "kind": "audio", "ffprobe": "{}"}],
    }
    lang = {
        "source": source,
        "blockers": [],
        "by_uid": {uid: {"state": "consistent", "reasons": []}},
    }
    policy = {
        "source": source,
        "library": content,
        "result": {
            "status": "advisory",
            "by_uid": {
                uid: {
                    "advice": {
                        "action": "keep",
                        "name": "private track title",
                        "language": None,
                        "language_ietf": None,
                    },
                    "reasons": ["private reason"],
                }
            },
        },
    }
    return {
        "schema_version": 1,
        "command": "inspect",
        "ok": True,
        "result": {
            "input": str(path),
            "mode": "media_v1",
            "manifest": {"inventory": inv, "unverified": sorted(apsis._LIMITS)},
            "languages": lang,
            "policy": policy,
        },
    }


def captured(binary, content, path):
    return 0, json.dumps(wire(path, content)).encode()


@pytest.mark.parametrize(
    "bad",
    [
        {"apsis_cli": "apsis"},
        {"apsis_cli": "/a/../apsis"},
        {"mode": "apply", "apsis_cli": "/apsis"},
        {"mode": "off", "apsis_cli": "/apsis"},
        {
            "apsis_cli": "/apsis",
            "ugiat": {"key_file": "/not/open/key", "cache_dir": "/not/open/cache"},
        },
    ],
)
def test_invalid_config(bad):
    with pytest.raises(ValidationError):
        profile(**bad)


@pytest.mark.parametrize(
    "field,value",
    [
        ("ok", 1),
        ("command", "plan"),
        ("schema_version", True),
        ("error", {}),
        ("result.mode", "legacy_preview"),
        ("result.input", "/another.mkv"),
        ("result.policy.library", "anime"),
        ("result.manifest.inventory.source", {}),
        ("result.languages.source.inode", 3),
        ("result.policy.source.size", "00000"),
        ("result.manifest.unverified", []),
        ("result.manifest.inventory.tracks", {}),
        ("result.manifest.inventory.streams", []),
        ("result.manifest.inventory.blockers", [{}]),
        (
            "result.languages.blockers",
            [{"code": "conflict", "field": "private title", "uid": None}],
        ),
        ("result.policy.result.status", "verified"),
        ("result.policy.result.status", "blocked"),
        ("result.languages.by_uid", {}),
        ("result.policy.result.by_uid", {}),
        ("result.languages.by_uid.18446744073709551615.state", "uncertain"),
        (
            "result.policy.result.by_uid.18446744073709551615.advice",
            {"action": "execute"},
        ),
        (
            "result.policy.result.by_uid.18446744073709551615.advice",
            {"action": "keep"},
        ),
        (
            "result.policy.result.by_uid.18446744073709551615.advice",
            {"action": "propose_exclusion", "anchor_uid": "4"},
        ),
    ],
)
def test_broken_contract_is_not_an_observation(tmp_path, monkeypatch, field, value):
    path = tmp_path / "private file.mkv"
    path.touch()
    payload = wire(path, "tv")
    obj = payload
    *parents, key = field.split(".")
    for member in parents:
        obj = obj[member]
    obj[key] = value
    monkeypatch.setattr(apsis, "_capture", lambda *_: (0, json.dumps(payload).encode()))
    with pytest.raises(apsis.Failure, match="^(invalid_media_v1|source_changed)$"):
        apsis.inspect_media("/bin/apsis", "tv", path)


@pytest.mark.parametrize(
    "case", ["duplicate", "alias", "absent", "duplicate_key", "blocked"]
)
def test_uid_binding_and_blocked(tmp_path, monkeypatch, case):
    path = tmp_path / "file.mkv"
    path.touch()
    payload = wire(path, "tv")
    result = payload["result"]
    tracks = result["manifest"]["inventory"]["tracks"]
    blocker = {"uid": None, "code": "invalid_identity", "field": "private text"}
    if case == "blocked":
        tracks[0]["uid"] = None
        result["manifest"]["inventory"]["blockers"] = [blocker]
        result["languages"].update(by_uid={}, blockers=[blocker])
        result["policy"]["result"] = {"status": "blocked", "blockers": [blocker]}
    elif case == "duplicate":
        tracks.append(tracks[0])
    elif case == "alias":
        tracks[0]["uid"] = "01"
    elif case == "absent":
        tracks[0]["uid"] = None
    raw = json.dumps(payload).encode()
    if case == "duplicate_key":
        raw = raw.replace(b'"ok": true', b'"ok": false, "ok": true')
    monkeypatch.setattr(apsis, "_capture", lambda *_: (0, raw))
    if case == "blocked":
        status, counts = apsis.inspect_media("/bin/apsis", "tv", path)
        assert status == "rust_blocked" and "rust_advice_tracks" not in counts
        assert (
            counts["rust_blocker_rows"]
            == counts["rust_blocker_files"]
            == {"invalid_identity": 1}
        )
    else:
        with pytest.raises(apsis.Failure, match="invalid_media_v1"):
            apsis.inspect_media("/bin/apsis", "tv", path)


def extended_wire(path):
    payload = wire(path, "tv")
    result = payload["result"]
    inv = result["manifest"]["inventory"]
    lang = result["languages"]["by_uid"]
    rows = result["policy"]["result"]["by_uid"]
    first = next(iter(rows))
    for i, uid in enumerate((first, "2", "3", "4")):
        kind = "audio" if i < 2 else "subtitle"
        if i:
            inv["tracks"].append(
                dict(
                    inv["tracks"][0],
                    kind=kind,
                    uid=uid,
                    mkvmerge_id=i + 10,
                    mapping={"status": "unique", "global_index": i, "type_index": i},
                )
            )
            inv["streams"].append(
                {"global_index": i, "kind": kind, "ffprobe": "private opaque evidence"}
            )
            rows[uid] = copy.deepcopy(rows[first])
        lang[uid] = {
            "language": "es",
            "region": "MX",
            "state": "consistent",
            "reasons": [],
            "title_roles": [],
            "flag_roles": [],
        }
        rows[uid]["suggestions"] = {
            "name": "private track title",
            "language": "spa",
            "language_ietf": "es-MX",
        }
    rows["3"] = {
        "advice": {"action": "review"},
        "reasons": ["protected_role", "name_collision"],
        "suggestions": {"language": "spa"},
    }
    lang["3"]["title_roles"] = ["sdh"]
    rows["4"] = {"advice": {"action": "review"}, "reasons": ["uncertain_language"]}
    lang["4"].update(region=None, state="uncertain", reasons=["region_unconfirmed"])
    empty = {
        "audio": {"state": "not_observed", "uids": []},
        "special_subtitles": [],
        "unknown_role_subtitles": [],
        "forced_subtitles": {"state": "indeterminate", "uids": []},
        "full_subtitles": {"state": "indeterminate", "uids": []},
    }
    variants = {v: copy.deepcopy(empty) for v in ("es-MX", "es-419", "es-ES")}
    variants["es-MX"].update(
        audio={"state": "observed", "uids": [first, "2"]}, special_subtitles=["3"]
    )
    result["coverage"] = {
        "source": inv["source"],
        "result": {
            "status": "advisory",
            "by_declared_variant": variants,
            "unresolved_audio": [],
            "unresolved_subtitles": ["4"],
            "review_groups": [
                {
                    "language": "es",
                    "kind": "audio",
                    "by_variant": {"es-MX": [first, "2"]},
                }
            ],
        },
    }
    return payload


def inspect_payload(monkeypatch, path, payload, rc=0):
    monkeypatch.setattr(
        apsis, "_capture", lambda *_: (rc, json.dumps(payload).encode() + b"\n")
    )
    return apsis.inspect_media("/bin/apsis", "tv", path)


def test_extended_counts_by_file_track_and_kind(tmp_path, monkeypatch):
    path = tmp_path / "private.mkv"
    path.touch()
    status, c = inspect_payload(monkeypatch, path, extended_wire(path))
    assert status == "rust_advisory"
    assert not any("outside_profile" in key for key in c)  # older producer
    assert c["rust_advice_tracks"] == {"review": 2, "keep": 2}
    assert c["rust_action_tracks"] == {
        "audio:keep": 2,
        "audio:rename": 2,
        "audio:retag": 2,
        "subtitle:review": 2,
        "subtitle:retag": 1,
    }
    assert c["rust_action_files"] == dict.fromkeys(c["rust_action_tracks"], 1)
    assert (
        c["rust_reason_tracks"]["subtitle:name_collision"]
        == c["rust_role_tracks"]["subtitle:title_roles:sdh"]
        == 1
    )
    assert c["rust_review_groups"] == {"audio": 1} and c[
        "rust_group_member_tracks"
    ] == {"audio": 2}
    assert (
        c["rust_coverage_files"]["es-419:audio:not_observed"]
        == c["rust_coverage_files"]["es-ES:full_subtitles:indeterminate"]
        == 1
    )
    assert c["rust_coverage_tracks"] == {
        "es_other_declared:audio": 2,
        "es_other_declared:special_subtitles": 1,
        "unresolved_subtitles": 1,
    }
    assert all(
        s not in json.dumps(c) for s in ("private", "es-MX", "18446744073709551615")
    )


@pytest.mark.parametrize(
    "field,value",
    [
        ("policy.result.by_uid.2.suggestions.name", "contradicts keep"),
        ("policy.result.by_uid.3.suggestions", {}),
        ("policy.result.by_uid.3.suggestions", {"name": None}),
        ("policy.result.by_uid.3.suggestions", {"name": "  "}),
        ("policy.result.by_uid.3.suggestions", {"execute": True}),
        ("policy.result.by_uid.4.suggestions", {"name": "private"}),
        ("coverage.source", {}),
        ("coverage.result.status", "blocked"),
        (
            "coverage.result.by_declared_variant.es-ES.full_subtitles.state",
            "not_observed",
        ),
        ("coverage.result.by_declared_variant.es-MX.audio.state", "indeterminate"),
        ("coverage.result.by_declared_variant.es-MX.audio.uids", ["2", "3"]),
        ("coverage.result.unresolved_subtitles", ["3", "4"]),
        ("coverage.result.unresolved_subtitles", []),
        (
            "coverage.result.review_groups",
            [{"language": "es", "kind": "audio", "by_variant": {"es-MX": ["2"]}}],
        ),
        (
            "coverage.result.review_groups",
            [{"language": "es", "kind": "audio", "by_variant": {"es-ES": ["2", "2"]}}],
        ),
        (
            "coverage.result.review_groups",
            [{"language": "private title", "kind": "audio", "by_variant": {}}],
        ),
        ("probe_blocker", "unknown_stream_codec"),
    ],
)
def test_invalid_additions_fail_closed(tmp_path, monkeypatch, field, value):
    path = tmp_path / "private.mkv"
    path.touch()
    payload = extended_wire(path)
    obj = payload["result"]
    *parents, key = field.split(".")
    for member in parents:
        obj = obj[member]
    obj[key] = value
    with pytest.raises(apsis.Failure, match="^(invalid_media_v1|source_changed)$"):
        inspect_payload(monkeypatch, path, payload)


@pytest.mark.parametrize(
    "counts",
    [
        None,
        [],
        {},
        {"language_only": 1},
        {"language_only": 1, "protected": 0, "private": 1},
        {"language_only": False, "protected": 1},
        {"language_only": 0, "protected": True},
        {"language_only": "1", "protected": 0},
        {"language_only": 0, "protected": 1.0},
        {"language_only": -1, "protected": 2},
        {"language_only": 0, "protected": 0},
        {"language_only": 1, "protected": 2},
        {"language_only": 2**64, "protected": 0},
    ],
)
def test_invalid_outside_profile_counts(tmp_path, monkeypatch, counts):
    path = tmp_path / "private.mkv"
    path.touch()
    payload = extended_wire(path)
    payload["result"]["coverage"]["result"]["outside_profile_subtitle_reviews"] = counts
    with pytest.raises(apsis.Failure, match="^invalid_media_v1$"):
        inspect_payload(monkeypatch, path, payload)


def test_outside_profile_sum_uses_only_subtitles_in_review(tmp_path, monkeypatch):
    path = tmp_path / "private.mkv"
    path.touch()
    payload = extended_wire(path)
    r = payload["result"]
    coverage = r["coverage"]["result"]
    labels = r["languages"]["by_uid"]
    rows = r["policy"]["result"]["by_uid"]
    # Two reviews and two subtitles, but only one reviewed subtitle.
    rows["2"] = {"advice": {"action": "review"}, "reasons": ["name_collision"]}
    labels["3"].update(language="ja", region=None)
    coverage["by_declared_variant"]["es-MX"]["special_subtitles"] = []
    labels["4"].update(state="consistent", language="en", reasons=[])
    coverage["unresolved_subtitles"] = []
    rows["4"] = {
        "advice": {
            "action": "keep",
            "name": None,
            "language": None,
            "language_ietf": None,
        },
        "reasons": ["retained_subtitle"],
    }
    counts = {"language_only": 0, "protected": 1}
    coverage["outside_profile_subtitle_reviews"] = counts
    _, c = inspect_payload(monkeypatch, path, payload)
    assert c["rust_advice_tracks"]["review"] == 2
    assert c["rust_outside_profile_subtitle_review_tracks"] == {"protected": 1}
    counts["language_only"] = 1
    with pytest.raises(apsis.Failure, match="^invalid_media_v1$"):
        inspect_payload(monkeypatch, path, payload)


@pytest.mark.parametrize(
    "field,role,reason",
    [
        ("full_subtitles", "full", "existing_title"),
        ("forced_subtitles", "forced", "protected_role"),
    ],
)
def test_plain_reported_subtitle_roles_remain_observable(
    tmp_path, monkeypatch, field, role, reason
):
    path = tmp_path / "private.mkv"
    path.touch()
    payload = extended_wire(path)
    r = payload["result"]
    r["languages"]["by_uid"]["3"]["title_roles"] = [role]
    r["policy"]["result"]["by_uid"]["3"]["reasons"] = [reason]
    v = r["coverage"]["result"]["by_declared_variant"]["es-MX"]
    v[field] = {"state": "observed", "uids": v["special_subtitles"]}
    v["special_subtitles"] = []
    status, c = inspect_payload(monkeypatch, path, payload)
    assert status == "rust_advisory"
    assert c["rust_coverage_tracks"][f"es_other_declared:{field}"] == 1
    assert c["rust_action_tracks"]["subtitle:retag"] == 1


def test_unknown_codec_counts_file_without_hiding_blockers(tmp_path, monkeypatch):
    path = tmp_path / "private.mkv"
    path.touch()
    payload = wire(path, "tv")
    result = payload["result"]
    inv = result["manifest"]["inventory"]
    inv["blockers"] = [
        {"code": "missing_evidence", "uid": None, "field": "private"}
    ] * 2
    result["policy"]["result"] = {"status": "blocked", "blockers": inv["blockers"]}
    result.update(
        probe_blocker="unknown_stream_codec",
        coverage={
            "source": inv["source"],
            "result": {"status": "blocked", "reason": "upstream_blocked"},
        },
    )
    status, c = inspect_payload(monkeypatch, path, payload)
    assert status == "rust_blocked" and c["rust_probe_blocker_files"] == {
        "unknown_stream_codec": 1
    }
    assert c["rust_blocker_rows"] == {"missing_evidence": 2} and c[
        "rust_blocker_files"
    ] == {"missing_evidence": 1}
    assert (
        c["rust_coverage_files"] == {"upstream_blocked": 1}
        and "rust_advice_tracks" not in c
    )
    coverage = result["coverage"]["result"]
    coverage["outside_profile_subtitle_reviews"] = {"language_only": 1, "protected": 0}
    with pytest.raises(apsis.Failure, match="^invalid_media_v1$"):
        inspect_payload(monkeypatch, path, payload)
    del coverage["outside_profile_subtitle_reviews"]
    for bad in ("mp3_header_missing", None, "private"):
        result["probe_blocker"] = bad
        with pytest.raises(apsis.Failure, match="invalid_media_v1"):
            inspect_payload(monkeypatch, path, payload)
    result["probe_blocker"] = "unknown_stream_codec"
    result["languages"]["by_uid"].clear()
    with pytest.raises(apsis.Failure, match="invalid_media_v1"):
        inspect_payload(monkeypatch, path, payload)


def executable(tmp, body):
    binary = tmp / "trusted cli"
    binary.write_text(f"#!{sys.executable}\nimport os, sys, time\n" + body)
    binary.chmod(0o700)
    return str(binary)


def test_one_argv_no_environment_leak(tmp_path, monkeypatch):
    path = tmp_path / "- private $title.mkv"
    path.touch()
    monkeypatch.setenv("UGIAT_KEY", "must not leak")
    binary = executable(
        tmp_path,
        f"assert sys.argv[1:] == {['inspect', '--media-v1', 'tv', '--', str(path)]!r}\n"
        "assert set(os.environ) <= {'PATH', 'LC_ALL', 'LC_CTYPE'}\n"
        "assert not sys.stdin.buffer.read()\n"
        f"print({captured(None, 'tv', path)[1].decode()!r})\n",
    )
    status, counts = apsis.inspect_media(binary, "tv", path)
    assert status == "rust_advisory" and counts["rust_advice_tracks"] == {"keep": 1}
    assert counts["rust_action_tracks"] == {"audio:keep": 1, "audio:rename": 1}
    assert "private" not in json.dumps(counts)


@pytest.mark.parametrize(
    "body,code",
    [
        ("os.write(1, b'X'*1001); time.sleep(30)", "cli_limit"),
        ("os.write(2, b'S'*101); time.sleep(30)", "cli_limit"),
        ("os.write(2, b'private diagnostic')", "cli_diagnostic"),
        ("sys.exit(5)", "cli_failed"),
        ("sys.exit(0)", "cli_failed"),  # nominal success, still has orphan probe
        ("os.write(1, b'{')", "invalid_media_v1"),
        ("os.write(1, b'\\xff')", "invalid_media_v1"),
        ("time.sleep(30)", "cli_timeout"),
    ],
)
def test_bounded_capture_reaps_cli_and_probe(tmp_path, monkeypatch, body, code):
    path = tmp_path / "source.mkv"
    path.touch()
    pids = tmp_path / "pids"
    probe = (
        "pid = os.fork()\nif pid == 0:\n os.setsid()\n time.sleep(30)\n sys.exit(0)\n"
        if code in {"cli_limit", "cli_timeout", "cli_failed"}
        else "pid = os.getpid()\n"
    )
    binary = executable(
        tmp_path,
        probe
        + f"with open({str(pids)!r}, 'w') as f: print(os.getpid(), pid, file=f)\n"
        + body,
    )
    monkeypatch.setattr(apsis, "_TIMEOUT", 1.5)
    monkeypatch.setattr(apsis, "_STDOUT", 1000)
    monkeypatch.setattr(apsis, "_STDERR", 100)
    start = time.monotonic()
    with pytest.raises(apsis.Failure, match=f"^{code}$"):
        apsis.inspect_media(binary, "movie", path)
    assert time.monotonic() - start < 6
    assert all(not Path(f"/proc/{pid}").exists() for pid in pids.read_text().split())


def test_stopping_synthetic_host_group_reaps_cli_and_detached_probe(tmp_path):
    # No signals to the test runner or any inherited group. The launcher owns
    # a brand-new session; its unreaped PID pins the group ID until wait().
    src = tmp_path / "in.mkv"
    src.touch()
    fifo = tmp_path / "ready"
    os.mkfifo(fifo)
    binary = executable(
        tmp_path,
        "sup = os.getppid()\ncli = os.getpid()\n"
        "if os.fork() == 0:\n os.setsid()\n"
        f" with open({str(fifo)!r}, 'w') as f: print(sup, cli, os.getpid(), file=f)\n"
        "time.sleep(10)\n",
    )
    script = "from _engine.apsis import inspect_media; import sys; inspect_media(sys.argv[1], 'tv', sys.argv[2])"
    ready = os.open(fifo, os.O_RDONLY | os.O_NONBLOCK)
    try:
        with subprocess.Popen(
            [sys.executable, "-B", "-c", script, binary, src],
            cwd=Path(apsis.__file__).resolve().parents[1],
            env={"PATH": os.defpath},
            start_new_session=True,
        ) as host:
            try:
                assert select.select([ready], [], [], 5)[0]
                sup, cli, probe = map(int, os.read(ready, 128).split())
                group = os.getpgid(host.pid)
                assert (
                    group == host.pid == os.getsid(host.pid) and group != os.getpgrp()
                )
                assert (
                    os.getsid(sup) == sup
                    and os.getsid(cli) == cli
                    and os.getsid(probe) == probe
                )
                fd = os.pidfd_open(sup)
                try:
                    os.killpg(group, signal.SIGTERM)
                    assert host.wait(timeout=5) == -signal.SIGTERM
                    assert select.select([fd], [], [], 5)[0], (
                        "subreaper did not exit on EOF"
                    )
                    assert not any(
                        Path(f"/proc/{pid}").exists() for pid in (cli, probe)
                    )
                finally:
                    os.close(fd)
            finally:
                host.kill()  # only this direct child, also on failed assertions
    finally:
        os.close(ready)


@pytest.mark.parametrize("case", ["replacement", "modified", "alias", "worker_copy"])
def test_stable_original(tmp_path, monkeypatch, case):
    path = tmp_path / "source.mkv"
    path.touch()
    alias = tmp_path / "alias.mkv"
    alias.symlink_to(path)
    other = tmp_path / "copy.mkv"
    other.touch()

    def change(binary, content, resolved):
        assert case != "worker_copy", (
            "must reject before inspecting unrelated worker input"
        )
        raw = captured(binary, content, resolved)
        if case == "replacement":
            other.replace(path)
        elif case == "modified":
            path.write_bytes(b"new")
        else:
            alias.unlink()
            alias.symlink_to(other)
        return raw

    monkeypatch.setattr(apsis, "_capture", change)
    with pytest.raises(apsis.Failure, match="source_changed"):
        apsis.inspect_media(
            "/apsis", "tv", other if case == "worker_copy" else path, original=alias
        )


@pytest.mark.parametrize("fails", [False, True])
def test_dry_hooks_fail_closed_private(plugin, tmp_path, monkeypatch, caplog, fails):  # noqa: F811
    src = tmp_path / "private file.mkv"
    src.touch()
    plugin._CFG.profiles["preview"] = profile(apsis_cli="/private/bin/apsis")
    caplog.set_level(logging.INFO)
    monkeypatch.setattr(
        apsis,
        "_capture",
        (lambda *_: (0, b"private diagnostic")) if fails else captured,
    )
    scan = {"path": str(src), "add_file_to_pending_tasks": True}
    expected = scan.copy()
    assert plugin.on_library_management_file_test(scan) == expected
    worker = {
        "file_in": str(src),
        "original_file_path": str(src),
        "exec_command": ["old"],
    }
    assert not plugin.on_worker_process(worker)["exec_command"]
    assert len(caplog.records) == 2
    assert (
        caplog.text.count('"status": "' + ("error" if fails else "rust_advisory") + '"')
        == 2
    )
    assert "private" not in caplog.text


def test_shadow_hooks_still_use_only_legacy(plugin, tmp_path, monkeypatch):  # noqa: F811
    src = str(tmp_path / "in.mkv")
    Path(src).touch()
    plugin._CFG.profiles["preview"] = profile(mode="shadow", apsis_cli="/never/call")
    calls = []

    def plan(*a, **k):
        calls.append("plan")
        return SimpleNamespace(should_skip=True)

    monkeypatch.setattr(
        apsis, "inspect_media", lambda *a, **kw: pytest.fail("Rust in shadow hook")
    )
    monkeypatch.setattr(plugin, "plan_file", plan)
    monkeypatch.setattr(plugin, "probe_file", lambda *a, **k: calls.append("probe"))
    assert plugin.on_library_management_file_test({"path": src}) == {"path": src}
    assert plugin.on_worker_process({"file_in": src})["exec_command"] == []
    assert calls == ["plan", "probe", "plan"]


def test_bad_configuration_does_not_run_or_log(plugin, tmp_path, monkeypatch, caplog):  # noqa: F811
    def broken(_):
        raise ValueError("private config")

    monkeypatch.setattr(plugin, "_CFG", None)
    monkeypatch.setattr(plugin, "load_config", broken)
    path = str(tmp_path / "private file.mkv")
    assert plugin.on_library_management_file_test({"path": path}) == {"path": path}
    assert plugin.on_worker_process({"file_in": path})["exec_command"] == []
    assert "private" not in caplog.text


def test_absent_and_selected_round_trip_without_synthesizing_null(tmp_path):
    cfg = config(tmp_path)
    for selected in (None, "/package/bin/apsis"):
        if selected:
            cfg.profiles["main"] = profile(mode="shadow", apsis_cli=selected)
        for data in (cfg.model_dump(), json.loads(cfg.model_dump_json())):
            options = data["profiles"]["main"]["normalization"]
            assert ("apsis_cli" in options) == bool(selected)
            restored = type(cfg).model_validate(data)
            assert restored.profiles["main"].normalization.apsis_cli == selected
            assert restored.model_dump() == data


@pytest.mark.parametrize("value", ["null", "", "''", "' '", "missing_module"])
def test_invalid_opt_in_never_falls_through(
    plugin,  # noqa: F811
    tmp_path,
    monkeypatch,
    caplog,
    value,
):
    from _engine import inventory

    secret = "private-config-marker"
    binary = "/private/bin/apsis"
    src = tmp_path / "private title.mkv"
    src.touch()
    caplog.set_level(logging.INFO)
    monkeypatch.setattr(
        inventory, "inventory_file", lambda *a: pytest.fail("Python fallback")
    )
    if value == "missing_module":
        plugin._CFG.profiles["preview"] = profile(apsis_cli=binary)
        original_import = builtins.__import__

        def broken(name, *args, **kwargs):
            if name == "_engine.apsis":
                raise ImportError(f"{binary}: {secret}")
            return original_import(name, *args, **kwargs)

        monkeypatch.setattr(builtins, "__import__", broken)
    else:
        data = plugin._CFG.model_dump()
        data["hardware"]["env"]["CANARY"] = secret
        data["profiles"]["preview"]["normalization"]["apsis_cli"] = "PLACEHOLDER"
        cfgfile = tmp_path / "private-config.yaml"
        cfgfile.write_text(
            yaml.safe_dump(data).replace(
                "apsis_cli: PLACEHOLDER", f"apsis_cli: {value}"
            )
        )
        monkeypatch.setattr(plugin, "_CFG", None)
        monkeypatch.setattr(plugin, "CONFIG_PATH", str(cfgfile))
    assert plugin.on_library_management_file_test({"path": str(src)}) == {
        "path": str(src)
    }
    assert (
        plugin.on_worker_process({"file_in": str(src), "exec_command": ["stale"]})[
            "exec_command"
        ]
        == []
    )
    assert len(caplog.records) == 2
    assert all(not rec.exc_info for rec in caplog.records)
    assert all(
        s not in caplog.text
        for s in (str(tmp_path), src.name, binary, secret, "Traceback")
    )
    assert (
        caplog.text.count(
            "adapter_error"
            if value == "missing_module"
            else "Invalid plugin configuration"
        )
        == 2
    )


def test_sweep_mixed_fingerprints_and_errors(tmp_path, monkeypatch, capsys):
    root = tmp_path / "media"
    binary = tmp_path / "private cli"
    binary.touch()
    cfg = config(root, content="by_subdir")
    cfg.profiles["main"] = profile("by_subdir", mode="shadow", apsis_cli=str(binary))
    cfg.profiles["reference"] = profile("anime", mode="shadow")
    cfg.libraries.append(
        cfg.libraries[0].model_copy(
            update={
                "name": "Reference",
                "profile": "reference",
                "path": str(root / "movies/ref"),
            }
        )
    )
    root, state, cfgfile, args = inputs(tmp_path, cfg)
    for name in ("movies/private.mkv", "shows/private.mkv", "movies/ref/private.mkv"):
        media = root / name
        media.parent.mkdir(parents=True, exist_ok=True)
        media.touch()
    seen = []

    def capture(binpath, content, path):
        seen.append((binpath, content))
        return captured(binpath, content, path)

    def reference(path, *args, **kwargs):
        assert path.parent.name == "ref"
        return {"source_identity": shadow.ugiat.identity(path.stat())}

    monkeypatch.setattr(apsis, "_capture", capture)
    monkeypatch.setattr(shadow, "inventory_file", reference)
    from _engine import normalization

    monkeypatch.setattr(
        normalization,
        "plan_normalization",
        lambda *_: {
            "classification": "noop",
            "blockers": [],
            "reasons": [],
            "warnings": [],
        },
    )
    result = run(args, capsys)
    assert sorted(seen) == [(str(binary), "movie"), (str(binary), "tv")]
    assert result["last_known"]["Reference"]["classification"] == {"noop": 1}
    main = result["last_known"]["Main"]
    assert main["classification"] == {"rust_advisory": 2}
    assert main["rust_advice_tracks"] == {"keep": 2}
    assert (
        main["rust_action_files"]
        == main["rust_action_tracks"]
        == {"audio:keep": 2, "audio:rename": 2}
    )
    assert (
        "private" not in json.dumps(result)
        and b"private" not in (state / shadow.DB).read_bytes()
    )
    assert run(args, capsys)["progress"]["skipped"] == 3
    binary.write_bytes(b"updated version")
    assert run(args, capsys)["progress"]["attempted"] >= 2
    monkeypatch.setattr(apsis, "_capture", lambda *_: (0, b"private secret"))
    for extra in (["--refresh"], []):
        result = run(args + extra, capsys, 1)
        assert result["progress"]["errors"] == 2 and "private" not in json.dumps(result)
    assert shadow.main(args + ["--compare-policy"]) == 2
    assert "compare_policy_requires_python" in capsys.readouterr().err
    monkeypatch.setattr(apsis, "_capture", capture)
    assert run(args, capsys)["progress"]["attempted"] == 2
    assert run(args, capsys)["progress"]["skipped"] == 3
    cfg.profiles["main"] = profile("by_subdir", mode="shadow")
    cfgfile.write_text(cfg.model_dump_json())
    monkeypatch.setattr(
        shadow,
        "inventory_file",
        lambda path, *a, **k: {"source_identity": shadow.ugiat.identity(path.stat())},
    )
    assert run(args, capsys)["last_known"]["Main"]["classification"] == {"noop": 2}


def media_error(code="media_type"):
    return {
        "schema_version": 1,
        "command": "inspect",
        "ok": False,
        "error": {"code": code, "message": "private diagnostic"},
    }


@pytest.mark.parametrize(
    "case",
    [
        "exit_0",
        "exit_3",
        "schema_bool",
        "command",
        "ok",
        "result",
        "code",
        "message",
        "json",
        "duplicate",
        "no_lf",
        "changed",
        "stderr",
    ],
)
def test_only_clean_stable_media_type_is_cacheable(tmp_path, monkeypatch, capsys, case):
    cfg = config(tmp_path / "media")
    binary = executable(
        tmp_path,
        "os.write(2, b'private stderr')\n"
        f"print({json.dumps(media_error())!r})\nsys.exit(5)\n",
    )
    cfg.profiles["main"] = profile(mode="shadow", apsis_cli=binary)
    root, state, _, args = inputs(tmp_path, cfg)
    (root / "00.mkv").touch()
    error = media_error()
    rc = 0 if case == "exit_0" else 3 if case == "exit_3" else 5
    error.update(
        {
            "schema_bool": {"schema_version": True},
            "command": {"command": "plan"},
            "ok": {"ok": 0},
            "result": {"result": {}},
        }.get(case, {})
    )
    if case == "code":
        error["error"]["code"] = "media_timeout"
    if case == "message":
        error["error"]["message"] = ""
    raw = json.dumps(error).encode() + b"\n"
    if case == "no_lf":
        raw = raw.rstrip()
    if case == "json":
        raw = b"private truncated output"
    if case == "duplicate":
        raw = raw.replace(b'"ok": false', b'"ok": false, "ok": false')

    def capture(binary, content, path):
        if case == "changed":
            with path.open("ab") as f:
                f.write(b"X")
        return rc, raw

    if case != "stderr":
        monkeypatch.setattr(apsis, "_capture", capture)
    for _ in range(2):
        result = run(args + ["--limit", "1"], capsys, 1)
        assert result["progress"]["errors"] == result["progress"]["attempted"] == 1
        assert result["last_known"]["Main"]["classification"] == {"error": 1}
        assert (
            "private" not in json.dumps(result)
            and b"private" not in (state / shadow.DB).read_bytes()
        )


@pytest.mark.parametrize("code", ["media_limit", "media_timeout"])
def test_tool_limits_remain_errors_once_per_file_per_run(
    tmp_path, monkeypatch, capsys, code
):
    binary = tmp_path / "private cli"
    binary.touch()
    cfg = config(tmp_path / "media")
    cfg.profiles["main"] = profile(mode="shadow", apsis_cli=str(binary))
    root, state, _, args = inputs(tmp_path, cfg)
    files = [root / f"private-{i}.mkv" for i in range(2)]
    for path in files:
        path.touch()
    calls = []

    def limit(_, __, path):
        calls.append(path)
        return 5, json.dumps(media_error(code)).encode() + b"\n"

    monkeypatch.setattr(apsis, "_capture", limit)
    for _ in range(2):  # no --refresh: errors are not cache hits
        calls.clear()
        report = run(args, capsys, 1)
        assert sorted(calls) == files
        assert report["progress"]["errors"] == report["progress"]["attempted"] == 2
        assert report["last_known"]["Main"] == {
            "classification": {"error": 2},
            "errors": {code: 2},
        }
        assert "private" not in json.dumps(report)
        assert b"private" not in (state / shadow.DB).read_bytes()


@pytest.mark.parametrize(
    "case,expected",
    [
        ("timeout", "media_timeout"),
        ("message_only", "cli_failed"),
        ("exit_zero", "invalid_media_v1"),
        ("result", "invalid_media_v1"),
        ("version", "invalid_media_v1"),
        ("no_lf", "invalid_media_v1"),
        ("blocker", "invalid_media_v1"),
        ("source", "invalid_media_v1"),
        ("changed", "source_changed"),
    ],
)
def test_only_valid_tool_error_codes_propagate(tmp_path, monkeypatch, case, expected):
    path = tmp_path / "private.mkv"
    path.touch()
    payload = media_error("media_limit")
    if case == "timeout":
        payload["error"]["code"] = "media_timeout"
    elif case == "message_only":
        payload["error"].update(code="private", message="media_limit")
    elif case == "result":
        payload["result"] = {}
    elif case == "version":
        payload["schema_version"] = True
    elif case == "blocker":
        payload["error"]["probe_blocker"] = "mp3_header_missing"
    elif case == "source":
        payload["error"]["source"] = {}

    def capture(*_):
        if case == "changed":
            path.write_bytes(b"new")
        return (0 if case == "exit_zero" else 5), json.dumps(payload).encode() + (
            b"" if case == "no_lf" else b"\n"
        )

    monkeypatch.setattr(apsis, "_capture", capture)
    with pytest.raises(apsis.Failure, match=f"^{expected}$"):
        apsis.inspect_media("/bin/apsis", "tv", path)


def mp3_error(path):
    payload = media_error()
    payload["error"].update(
        code="media_failed",
        probe_blocker="mp3_header_missing",
        source=wire(path, "tv")["result"]["policy"]["source"],
    )
    return payload


@pytest.mark.parametrize(
    "case",
    [
        "generic",
        "wrong_error",
        "unknown_reason",
        "wrong_reason",
        "missing_source",
        "stale_source",
        "mixed",
        "wrong_rc",
        "changed",
        "misplaced",
    ],
)
def test_only_confirmed_mp3_blocker_is_an_observation(tmp_path, monkeypatch, case):
    path = tmp_path / "private.mkv"
    path.touch()
    payload = mp3_error(path)
    error = payload["error"]
    if case == "generic":
        del error["source"], error["probe_blocker"]
    elif case == "wrong_error":
        error["code"] = "media_type"
    elif case in ("unknown_reason", "wrong_reason"):
        error["probe_blocker"] = (
            "private" if case == "unknown_reason" else "unknown_stream_codec"
        )
    elif case == "missing_source":
        del error["source"]["ctime_ns"]
    elif case == "stale_source":
        error["source"]["size"] = "100"
    elif case == "mixed":
        payload["result"] = {}
    elif case == "misplaced":
        payload["probe_blocker"] = error.pop("probe_blocker")

    def capture(*_):
        if case == "changed":
            path.write_bytes(b"new")
        return (0 if case == "wrong_rc" else 5), json.dumps(payload).encode() + b"\n"

    monkeypatch.setattr(apsis, "_capture", capture)
    failure = (
        "cli_failed"
        if case == "generic"
        else "source_changed"
        if case in ("missing_source", "stale_source", "changed")
        else "invalid_media_v1"
    )
    with pytest.raises(apsis.Failure, match=f"^{failure}$"):
        apsis.inspect_media("/bin/apsis", "tv", path)


@pytest.mark.parametrize(
    "case",
    [
        "protected_rename",
        "collision_rename",
        "role_rename",
        "sdh_full",
        "sdh_forced",
        "protected_full",
        "special_group",
    ],
)
def test_typed_contradictions_retry_until_clean(tmp_path, monkeypatch, capsys, case):
    binary = tmp_path / "fake cli"
    binary.touch()
    cfg = config(tmp_path / "media", content="tv")
    cfg.profiles["main"] = profile("tv", mode="shadow", apsis_cli=str(binary))
    root, _, _, args = inputs(tmp_path, cfg)
    path = root / "private.mkv"
    path.touch()
    clean = extended_wire(path)
    bad = copy.deepcopy(clean)
    r = bad["result"]
    lang = r["languages"]["by_uid"]
    rows = r["policy"]["result"]["by_uid"]
    v = r["coverage"]["result"]["by_declared_variant"]["es-MX"]
    if case.endswith("_rename"):
        rows["3"]["suggestions"]["name"] = "private"
        rows["3"]["reasons"] = {
            "role_rename": ["existing_title"],
            "protected_rename": ["protected_role"],
            "collision_rename": ["name_collision"],
        }[case]
        if case != "role_rename":
            lang["3"]["title_roles"] = []
    elif case == "special_group":
        rows["2"] = {"advice": {"action": "review"}, "reasons": ["existing_title"]}
    else:
        field = "forced_subtitles" if case == "sdh_forced" else "full_subtitles"
        v[field] = {"state": "observed", "uids": v["special_subtitles"]}
        v["special_subtitles"] = []
        if case == "protected_full":
            lang["3"]["title_roles"] = ["full"]
    monkeypatch.setattr(apsis, "_capture", lambda *_: (0, json.dumps(bad).encode()))
    for _ in range(2):
        result = run(args, capsys, 1)
        assert result["progress"]["errors"] == result["progress"]["attempted"] == 1
        main = result["last_known"]["Main"]
        assert (
            main["classification"] == {"error": 1} and "rust_action_tracks" not in main
        )
    monkeypatch.setattr(apsis, "_capture", lambda *_: (0, json.dumps(clean).encode()))
    main = run(args, capsys)["last_known"]["Main"]
    assert main["classification"] == {"rust_advisory": 1}
    assert main["rust_action_tracks"]["subtitle:retag"] == 1
    assert main["rust_coverage_tracks"]["es_other_declared:special_subtitles"] == 1
    assert "subtitle:rename" not in main["rust_action_tracks"]
    assert run(args, capsys)["progress"]["skipped"] == 1


def test_shadow_mp3_blocker_reuses_normal_invalidation(tmp_path, monkeypatch, capsys):
    binary = tmp_path / "fake cli"
    binary.touch()
    cfg = config(tmp_path / "media")
    cfg.profiles["main"] = profile(mode="shadow", apsis_cli=str(binary))
    root, state, _, args = inputs(tmp_path, cfg)
    path = root / "private.mkv"
    path.touch()
    monkeypatch.setattr(
        apsis,
        "_capture",
        lambda _, __, path: (5, json.dumps(mp3_error(path)).encode() + b"\n"),
    )
    for change in (None, "source", "binary", "refresh"):
        if change in ("source", "binary"):
            (path if change == "source" else binary).write_bytes(b"new")
        report = run(args + (["--refresh"] if change == "refresh" else []), capsys)
        assert (
            report["progress"]["attempted"] == 1 and report["progress"]["errors"] == 0
        )
        assert report["last_known"]["Main"] == {
            "classification": {"rust_blocked": 1},
            "rust_probe_blocker_files": {"mp3_header_missing": 1},
        }
        assert run(args, capsys)["progress"]["skipped"] == 1
    assert b"private" not in (state / shadow.DB).read_bytes()


@pytest.fixture
def synthetic(tmp_path):
    binary = os.environ.get("APSIS_TEST_CLI")
    if not binary:
        pytest.skip(
            "set APSIS_TEST_CLI to an absolute trusted packaged CLI for the smoke test"
        )
    path = tmp_path / "private title.mkv"
    subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=0.1",
            "-c:a",
            "flac",
            "-threads",
            "1",
            "-metadata:s:a:0",
            "language=eng",
            str(path),
        ],
        check=True,
    )
    return path, binary


def test_packaged_cli_preserves_collisions_roles_and_uncertainty(synthetic, tmp_path):
    src, binary = synthetic
    sub = tmp_path / "private.srt"
    sub.write_text("1\n00:00:00,000 --> 00:00:00,100\nX\n")
    mkv = tmp_path / "private-regions.mkv"
    argv = ["mkvmerge", "-q", "-o", mkv, src]
    for tag, title, forced in [
        ("es-MX", "SRT", "0"),
        ("es-MX", "Spanish", "0"),
        ("es", "Full", "0"),
        ("es-ES", "Forced", "1"),
        ("ja", "Edition A", "0"),
        ("ja", "Edition B", "0"),
        ("ja", "Forced", "1"),
    ]:
        argv.extend(
            [
                "--language",
                f"0:{tag}",
                "--track-name",
                f"0:{title}",
                "--forced-display-flag",
                f"0:{forced}",
                sub,
            ]
        )
    subprocess.run(argv, check=True, timeout=15)
    before = mkv.read_bytes()
    status, c = apsis.inspect_media(binary, "tv", mkv)
    assert status == "rust_advisory"
    assert c["rust_reason_tracks"]["subtitle:name_collision"] == 2
    assert "subtitle:rename" not in c["rust_action_tracks"]
    assert c["rust_role_tracks"]["subtitle:flag_roles:forced"] == 2
    assert c["rust_outside_profile_subtitle_review_tracks"] == {
        "language_only": 2,
        "protected": 1,
    }
    assert c["rust_outside_profile_subtitle_review_files"] == {
        "language_only": 1,
        "protected": 1,
    }
    assert c["rust_coverage_tracks"]["es-ES:forced_subtitles"] == 1
    assert c["rust_coverage_tracks"]["unresolved_subtitles"] == 1
    assert c["rust_coverage_files"]["es-419:full_subtitles:indeterminate"] == 1
    assert "private" not in json.dumps(c) and mkv.read_bytes() == before


def test_packaged_cli_reports_oversized_codec_private_data(synthetic, tmp_path):
    src, binary = synthetic
    # ASS headers become CodecPrivate; mkvmerge -J hex-encodes the 5 MiB
    # comment block. The real tool hits the CLI budget, not the adapter pipe.
    sub = tmp_path / "private.ass"
    sub.write_text(
        "[Script Info]\nScriptType: v4.00+\n"
        + (";" + "x" * 1022 + "\n") * 5120
        + "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
        "Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,x\n"
    )
    mkv = tmp_path / "private-limit.mkv"
    subprocess.run(["mkvmerge", "-q", "-o", mkv, src, sub], check=True, timeout=15)
    before = mkv.read_bytes()
    with pytest.raises(apsis.Failure, match="^media_limit$"):
        apsis.inspect_media(binary, "tv", mkv)
    assert mkv.read_bytes() == before


def test_packaged_webm_limit_advances(synthetic, tmp_path, capsys):
    src, binary = synthetic
    cfg = config(tmp_path / "media")
    cfg.profiles["main"] = profile(mode="shadow", apsis_cli=binary)
    root, _, _, args = inputs(tmp_path, cfg)
    webm, mkv = root / "00.mkv", root / "01.mkv"
    subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-loglevel",
            "error",
            "-i",
            str(src),
            "-c:a",
            "libopus",
            "-threads",
            "1",
            "-f",
            "webm",
            str(webm),
        ],
        check=True,
    )
    shutil.copyfile(src, mkv)
    before = webm.read_bytes(), mkv.read_bytes()
    args += ["--limit", "1"]
    first = run(args, capsys)
    assert first["progress"]["attempted"] == 1 and first["progress"]["errors"] == 0
    assert first["last_known"]["Main"]["classification"] == {"rust_out_of_scope": 1}
    second = run(args, capsys)
    assert second["progress"]["skipped"] == second["progress"]["attempted"] == 1
    assert second["last_known"]["Main"]["classification"] == {
        "rust_out_of_scope": 1,
        "rust_advisory": 1,
    }
    assert run(args, capsys)["progress"]["skipped"] == 2
    assert (webm.read_bytes(), mkv.read_bytes()) == before


def test_real_packaged_cli_synthetic(
    synthetic,
    plugin,  # noqa: F811
    tmp_path,
    capsys,
    caplog,
):
    src, binary = synthetic
    before = src.read_bytes()
    plugin._CFG.profiles["preview"] = profile(apsis_cli=binary)
    caplog.set_level(logging.INFO)
    assert plugin.on_library_management_file_test({"path": str(src)}) == {
        "path": str(src)
    }
    worker = {
        "original_file_path": str(src),
        "file_in": str(src),
        "file_out": str(tmp_path / "out.mkv"),
    }
    assert plugin.on_worker_process(worker)["exec_command"] == []
    assert (
        caplog.text.count('"status": "rust_advisory"') == 2
        and "private" not in caplog.text
    )
    cfg = config(tmp_path / "media")
    cfg.profiles["main"] = profile("movie", mode="shadow", apsis_cli=binary)
    root, state, _, args = inputs(tmp_path, cfg)
    media = root / src.name
    shutil.copyfile(src, media)
    summary = run(args, capsys)
    main = summary["last_known"]["Main"]
    assert main["classification"] == {"rust_advisory": 1}
    assert main["rust_coverage_files"]["es-ES:audio:not_observed"] == 1
    assert main["rust_action_tracks"]["audio:rename"] == 1
    assert run(args, capsys)["progress"]["skipped"] == 1
    assert (
        "private" not in json.dumps(summary)
        and b"private" not in (state / shadow.DB).read_bytes()
    )
    assert (
        media.read_bytes() == src.read_bytes() == before
        and not Path(worker["file_out"]).exists()
    )
