"""Hook parity and the isolated Linux sweep using synthetic inputs only."""

import json
import logging
import os
import shutil
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest
from pydantic import ValidationError
from test_cache_worker import job  # noqa: F401
from test_normalization import fixture, plugin, profile  # noqa: F401
from test_ugiat_report import setup, warm

import shadow_scan as shadow
from _engine import (
    command,
    config as models,
    inventory,
    normalization,
    plan,
    probe,
    ugiat,
)
from _engine.config import PyflowsConfig


def config(root, *, mode="shadow", content="movie", evidence=None):
    return PyflowsConfig(
        profiles={"main": profile(content, mode=mode, ugiat=evidence)},
        libraries=[dict(name="Main", profile="main", path=str(root))],
    )


@pytest.mark.parametrize(
    "bad",
    [
        dict(mode="shadow", content_class=None),
        dict(mode="shadow", policy_version=None),
        dict(mode="shadow", policy_version="v2"),
        dict(mode="dry_run", content_class="by_subdir"),
        dict(mode="apply"),
        dict(mode="shadow", content_class="kids"),
    ],
)
def test_shadow_strict(bad):
    with pytest.raises(ValidationError):
        profile(**bad)


@pytest.mark.parametrize(
    "scenario", ["work", "skip", "probe_failure", "builder_failure", "gone", "sidecar"]
)
@pytest.mark.parametrize("prior", [True, False, None])
def test_legacy_and_shadow_have_identical_hooks(
    plugin,  # noqa: F811
    tmp_path,
    monkeypatch,
    scenario,
    prior,
    caplog,
):
    src = tmp_path / ("input.srt" if scenario == "sidecar" else "input.mkv")
    if scenario != "gone":
        src.write_bytes(b"input")
    calls = []

    def run(argv, **kwargs):
        calls.append((argv, kwargs))
        assert argv[0] == plugin.FFPROBE and "-show_format" not in argv
        if scenario == "probe_failure":
            raise OSError("probe failed")
        streams = (
            []
            if scenario == "skip"
            else [
                dict(index=0, codec_type="video", codec_name="h264"),
                dict(
                    index=1,
                    codec_type="audio",
                    codec_name="aac",
                    channels=2,
                    tags={"language": "eng"},
                ),
            ]
        )
        return SimpleNamespace(stdout=json.dumps(dict(streams=streams)))

    def build(*args, **kwargs):
        if scenario == "builder_failure":
            raise RuntimeError("command failed")
        return command.build_encode_command(*args, **kwargs)

    def forbidden(*args, **kwargs):
        pytest.fail("shadow must not execute from hooks")

    monkeypatch.setattr(subprocess, "run", run)
    monkeypatch.setattr(subprocess, "Popen", forbidden)
    monkeypatch.setattr(inventory, "inventory_file", forbidden)
    monkeypatch.setattr(ugiat, "private_read", forbidden)
    monkeypatch.setattr(plugin, "plan_file", plan.plan_file)
    monkeypatch.setattr(plugin, "probe_file", probe.probe_file)
    monkeypatch.setattr(plugin, "build_encode_command", build)
    caplog.set_level(logging.INFO, logger=plugin.logger.name)
    results = []
    for mode in ("off", "shadow"):
        calls.clear()
        cfg = config(
            tmp_path,
            mode=mode,
            evidence=None
            if mode == "off"
            else dict(cache_dir="/not/read", key_file="/not/read/key"),
        )
        before = cfg.model_dump()
        monkeypatch.setattr(plugin, "_CFG", cfg)
        scan = dict(path=str(src), prior_plugin="kept")
        if prior is not None:
            scan["add_file_to_pending_tasks"] = prior
        worker = dict(
            original_file_path=str(src),
            file_in=str(src),
            file_out=str(tmp_path / "cache.mp4"),
            exec_command=["old"],
            repeat=True,
            prior_plugin=10,
        )
        assert plugin.on_library_management_file_test(scan) is scan
        assert plugin.on_worker_process(worker) is worker
        assert before == cfg.model_dump()
        results.append((scan, worker, list(calls)))
    assert results[0] == results[1]
    assert "MKV preview:" not in caplog.text
    if scenario == "work":
        assert (
            scan["add_file_to_pending_tasks"]
            and worker["exec_command"]
            and len(calls) == 3
        )
    else:
        assert worker["exec_command"] == []


def test_nested_dry_run_wins_over_shadow(plugin, tmp_path, monkeypatch):  # noqa: F811
    cfg = plugin._CFG
    cfg.profiles["outer"] = profile(mode="shadow")
    inner = str(tmp_path / "inner.mkv")
    outer = str(tmp_path.parent / "outer.mkv")
    for original, source in (
        (inner, outer),
        (outer, inner),
        (f"{tmp_path.parent}/./{tmp_path.name}/inner.mkv", inner),
    ):
        request = dict(
            original_file_path=original, file_in=source, exec_command=["old"]
        )
        assert not plugin.on_worker_process(request)["exec_command"]
    assert plugin.on_library_management_file_test({"path": inner}) == {"path": inner}


def inputs(tmp_path, cfg=None):
    root = tmp_path / "media"
    root.mkdir(exist_ok=True)
    state = tmp_path / "report"
    state.mkdir(mode=0o700)
    cfg = cfg or config(root)
    path = tmp_path / "config.json"
    path.write_text(cfg.model_dump_json())
    args = [
        "run",
        "--config",
        str(path),
        "--state-dir",
        str(state),
        "--ffprobe",
        "ffprobe",
    ]
    return root, state, path, args


def run(args, capsys, code=0):
    assert shadow.main(args) == code
    out = capsys.readouterr()
    assert not out.err
    return json.loads(out.out)


def test_external_cli_real_mkv_resume_refresh_and_rollup(tmp_path, job):  # noqa: F811
    root, state, path, args = inputs(tmp_path)
    media = root / "private title.MKV"
    shutil.copyfile(job[2], media)
    before = media.read_bytes()

    def cli(*extra):
        result = subprocess.run(
            [sys.executable, "-B", shadow.__file__, *args, *extra],
            capture_output=True,
            timeout=30,
            check=True,
        )
        assert not result.stderr and b"private title" not in result.stdout
        return json.loads(result.stdout)

    result = cli()
    assert result["progress"]["attempted"] == 1
    assert result["last_known"]["Main"]["classification"] == {"existing_encode": 1}
    assert result["last_known"]["Main"]["reasons"]["video_encode"] == 1
    assert cli()["progress"]["skipped"] == 1
    assert cli("--refresh")["progress"]["attempted"] == 1
    cfg = config(root, content="tv")
    path.write_text(cfg.model_dump_json())
    assert cli()["progress"]["attempted"] == 1
    assert media.read_bytes() == before
    db = state / shadow.DB
    assert db.stat().st_mode & 0o077 == 0
    assert (
        b"private title" not in db.read_bytes()
        and b"Synthetic attachment data" not in db.read_bytes()
    )
    assert not any(p.name != "private title.MKV" for p in root.iterdir())


def test_scope_nested_libraries_subdirs_and_limit(tmp_path, monkeypatch, capsys):
    root = tmp_path / "media"
    cfg = config(root, content="by_subdir")
    cfg.profiles.update(
        avoid=profile(mode="off"), dry=profile(), anime=profile("anime", mode="shadow")
    )
    for sub in ("avoid", "dry", "anime"):
        lib = cfg.libraries[0].model_copy(
            update={"path": str(root / "movies" / sub), "profile": sub, "name": sub}
        )
        cfg.libraries.append(lib)
    root, state, _, args = inputs(tmp_path, cfg)
    for name in (
        "movies/a.mkv",
        "shows/b.MKV",
        "movies/anime/c.mkv",
        "movies/avoid/no.mkv",
        "movies/dry/no.mkv",
        "movies/.hidden.mkv",
        "shows/.folder/no.mkv",
        "other/no.mkv",
        "unknown.mkv",
        "movies/x.srt",
        "shows/y.mp4",
    ):
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"input")
    (root / "movies" / "alias.mkv").symlink_to(root / "other" / "no.mkv")
    (root / "shows" / "link").symlink_to(root / "other")
    os.mkfifo(root / "shows" / "pipe.mkv")
    checked = []

    def analyze(path, fd, source, ffprobe, profile, content, refs):
        checked.append((path.name, content))
        return "noop", {}

    monkeypatch.setattr(shadow, "analyze", analyze)
    result = run(args + ["--limit", "1"], capsys)
    assert result["progress"]["state"] == "limited" and len(checked) == 1
    result = run(args, capsys)
    assert result["progress"]["skipped"] == 1 and result["progress"]["attempted"] == 2
    assert sorted(checked) == [("a.mkv", "movie"), ("b.MKV", "tv"), ("c.mkv", "anime")]
    assert result["last_known"]["Main"]["classification"] == {"noop": 2}
    assert result["last_known"]["anime"]["classification"] == {"noop": 1}
    assert run(["status", "--state-dir", str(state)], capsys) == result


def test_five_shadow_profiles_are_copied_not_mutated(tmp_path, monkeypatch, capsys):
    root, _, _, args = inputs(tmp_path)
    names = ("movie", "tv", "anime", "kids", "documentary")
    cfg = PyflowsConfig(
        profiles={
            n: profile(n if n in names[:3] else "by_subdir", mode="shadow")
            for n in names
        },
        libraries=[dict(name=n, path=str(root / n), profile=n) for n in names],
    )
    saved = cfg.model_dump()
    for name in names:
        for folder in ("",) if name in names[:3] else ("movies", "shows"):
            path = root / name / folder / "file.mkv"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"input")
    seen = []

    def capture(src, profile):
        assert profile.normalization.mode == "dry_run"
        seen.append(profile.normalization.content_class)
        return dict(
            classification="blocked",
            reasons=[],
            warnings=["warning:12"],
            blockers=["reason:95"],
        )

    monkeypatch.setattr(models, "load_config", lambda *a: cfg)
    monkeypatch.setattr(
        shadow,
        "inventory_file",
        lambda path, *a, **kw: dict(
            fixture(), source_identity=ugiat.identity(path.stat())
        ),
    )
    monkeypatch.setattr(normalization, "plan_normalization", capture)
    result = run(args, capsys)
    assert result["progress"]["attempted"] == 7
    assert seen == ["movie", "tv", "anime", "movie", "tv", "movie", "tv"]
    assert result["last_known"]["kids"]["blockers"] == {"reason": 2}
    assert result["last_known"]["documentary"]["warnings"] == {"warning": 2}
    assert saved == cfg.model_dump()


@pytest.mark.parametrize("code", ["unknown_stream_codec", "mp3_header_missing"])
def test_incomplete_probe_blocks_without_plan(tmp_path, monkeypatch, capsys, code):
    root, _, _, args = inputs(tmp_path)
    (root / "movie.mkv").write_bytes(b"fixture")
    src = fixture()
    del src["ffprobe"]["streams"][0]["codec_name"]

    def probe(*a, **kw):
        if code == "unknown_stream_codec":
            return inventory.assemble(src["mkv"], src["ffprobe"], src["headers"])
        return inventory._probe(["ffprobe", "-show_streams"])

    response = SimpleNamespace(stderr=b"[mp3float @ 0xABC123] Header missing\n")
    monkeypatch.setattr(subprocess, "run", lambda *a, **kw: response)
    monkeypatch.setattr(shadow, "inventory_file", probe)
    lib = run(args, capsys)["last_known"]["Main"]
    assert lib["classification"] == {"blocked": 1}
    assert lib["blockers"] == {code: 1}
    response.stderr += b"unexpected diagnostic"
    with pytest.raises(ValueError, match="probe diagnostics"):
        inventory._probe(["ffprobe", "-show_streams"])


def test_changes_and_errors_retried(tmp_path, monkeypatch, capsys):
    root, state, _, args = inputs(tmp_path)
    media = root / "movie.mkv"
    media.write_bytes(b"initial")

    def change(path, ffprobe, *, source_fd):
        old = ugiat.identity(os.fstat(source_fd))
        path.unlink()
        path.write_bytes(b"new")
        return dict(source_identity=old)

    monkeypatch.setattr(shadow, "inventory_file", change)
    monkeypatch.setattr(
        normalization,
        "plan_normalization",
        lambda *_: dict(classification="noop", reasons=[], warnings=[], blockers=[]),
    )
    result = run(args, capsys, 1)
    assert result["last_known"]["Main"]["errors"] == {"source_changed": 1}

    def fail(*a, **kw):
        raise OSError("private dialogue")

    monkeypatch.setattr(shadow, "inventory_file", fail)
    for _ in range(2):
        result = run(args, capsys, 1)
        assert (
            result["progress"]["errors"] == 1 and result["progress"]["attempted"] == 1
        )
        assert "private dialogue" not in json.dumps(result)
    monkeypatch.setattr(
        shadow,
        "inventory_file",
        lambda path, *a, **kw: dict(source_identity=ugiat.identity(path.stat())),
    )
    assert run(args, capsys)["last_known"]["Main"]["classification"] == {"noop": 1}
    assert run(args, capsys)["progress"]["skipped"] == 1
    media.write_bytes(b"changed")
    assert run(args, capsys)["progress"]["attempted"] == 1


def test_ugiat_authenticated_cache_changes_invalidate(tmp_path, monkeypatch, capsys):
    case = setup(tmp_path)
    path, src, policy = case
    media = tmp_path / "media"
    root, state, _, args = inputs(
        tmp_path, config(media, evidence=policy.normalization.ugiat)
    )
    path = path.rename(root / path.name)
    src["source_identity"] = ugiat.identity(path.stat())
    case = path, src, policy
    monkeypatch.setattr(shadow, "inventory_file", lambda *a, **kw: src)
    monkeypatch.setattr(
        subprocess, "Popen", lambda *a, **kw: pytest.fail("no inference")
    )
    result = run(args, capsys)
    assert result["last_known"]["Main"]["ugiat"]["missing_or_stale"] == 2
    assert run(args, capsys)["progress"]["skipped"] == 1
    files = warm(case)
    result = run(args, capsys)
    assert result["last_known"]["Main"]["ugiat"]["agreement"] == 2
    assert run(args, capsys)["progress"]["skipped"] == 1
    files[72].write_bytes(b"bad")
    result = run(args, capsys)
    assert result["last_known"]["Main"]["ugiat"]["invalid_entry"] == 1
    key = Path(policy.normalization.ugiat.key_file)
    assert key.read_bytes() not in (state / shadow.DB).read_bytes()
    assert all(
        f.stem.encode() not in (state / shadow.DB).read_bytes() for f in files.values()
    )
    key.chmod(0o600)
    key.write_bytes(os.urandom(32))
    assert run(args, capsys)["progress"]["attempted"] == 1


def test_state_must_not_share_an_empty_evidence_cache(tmp_path, capsys):
    cfg = config(
        tmp_path / "media",
        evidence=dict(
            cache_dir=str(tmp_path / "report"), key_file=str(tmp_path / "key")
        ),
    )
    _, state, _, args = inputs(tmp_path, cfg)
    assert shadow.main(args) == 2
    assert "state_overlaps_evidence" in capsys.readouterr().err
    assert not list(state.iterdir())


def test_lock_and_live_status(tmp_path, capsys):
    _, state, _, args = inputs(tmp_path)
    run(args, capsys)
    with shadow.database(state, True) as (db, _):
        shadow.checkpoint(db, {"state": "running", "attempted": 3})
        status = run(["status", "--state-dir", str(state)], capsys)
        assert status["writer_active"] and status["progress"]["attempted"] == 3
        assert shadow.main(args) == 2 and "writer_active" in capsys.readouterr().err
    assert run(args, capsys)["progress"]["state"] == "finished"


@pytest.mark.parametrize(
    "problem", ["inside", "link", "public", "other_file", "db_link", "limit"]
)
def test_invalid_destination(tmp_path, capsys, problem):
    root, state, _, args = inputs(tmp_path)
    if problem == "inside":
        other = root / "report"
        other.mkdir(mode=0o700)
        args += ["--state-dir", str(other)]
    if problem == "link":
        other = tmp_path / "link"
        other.symlink_to(state)
        args += ["--state-dir", str(other)]
    if problem == "public":
        state.chmod(0o755)
    if problem == "other_file":
        (state / "unrelated").touch()
    if problem == "db_link":
        (state / shadow.DB).symlink_to(root / "movie.mkv")
    if problem == "limit":
        args += ["--limit", "0"]
    assert shadow.main(args) == 2
    assert capsys.readouterr().err and not list(root.rglob("*.sqlite3"))
    assert not (root / "movie.mkv").exists()
