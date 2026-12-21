"""CPU-only host double. Never invokes the installed Unmanic application."""

import fcntl
import json
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from _engine import cache_worker as worker  # noqa: E402
from _engine.config import ProfileConfig  # noqa: E402


@pytest.fixture
def job(tmp_path):
    for binary in ("ffmpeg", "ffprobe", "mkvmerge", "mkvpropedit"):
        if not shutil.which(binary):
            pytest.skip("CPU fixture requires " + binary)
    cache = tmp_path / "cache"
    cache.mkdir(mode=0o700)
    source = tmp_path / "source.mkv"
    output = cache / "out.mkv"
    sidecar = tmp_path / "source.srt"
    sidecar.write_text("1\n00:00:00,000 --> 00:00:00,500\nHi\n\n")
    subprocess.run(
        [
            "ffmpeg",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=size=32x32:rate=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "1",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-c:a",
            "ac3",
            "v.mkv",
        ],
        cwd=tmp_path,
        check=True,
    )
    (tmp_path / "font.ttf").write_bytes(b"Synthetic attachment data")
    (tmp_path / "chapters.txt").write_text(
        "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Start\n"
    )
    (tmp_path / "tags.xml").write_text(
        "<Tags><Tag><Targets/><Simple><Name>NOTE</Name><String>Keep</String></Simple></Tag></Tags>"
    )
    subprocess.run(
        [
            "mkvmerge",
            "-q",
            "--disable-track-statistics-tags",
            "-o",
            str(source),
            "--attachment-mime-type",
            "font/ttf",
            "--attach-file",
            "font.ttf",
            "--chapters",
            "chapters.txt",
            "--global-tags",
            "tags.xml",
            "-T",
            "--no-global-tags",
            "v.mkv",
            "--language",
            "0:en",
            "--forced-display-flag",
            "0:1",
            str(sidecar),
            "--language",
            "0:es-ES",
            str(sidecar),
        ],
        cwd=tmp_path,
        check=True,
    )
    profile = ProfileConfig(
        video=dict(codec="hevc", skip_codecs=["h264"]),
        audio={},
        subtitles={},
        output={},
        normalization=dict(mode="dry_run", policy_version="v1", content_class="movie"),
    )
    data = dict(
        file_in=str(source),
        original_file_path=str(source),
        file_out=str(output),
        cache_path=str(cache),
        source_identity=worker.identity(source.stat()),
    )
    original, external = source.read_bytes(), sidecar.read_bytes()
    yield data, profile, source, output
    assert source.read_bytes() == original and sidecar.read_bytes() == external
    assert not [p for p in cache.iterdir() if p != output]


def facts_for(path):
    mkv = worker.inventory_file(path, "ffprobe")["mkv"]
    uid = mkv["tracks"][0]["properties"]["uid"]
    return dict(
        exact_edition=True,
        segment_uid=mkv["container"]["properties"]["segment_uid"],
        title="Synthetic edition",
        tracks={uid: dict(name="Video")},
    )


def test_padded_preview_never_executes(job, monkeypatch):
    data, profile, source, output = job
    padded = source.with_name("padded.mkv")
    raw = source.read_bytes() + bytes(928)
    padded.write_bytes(raw)
    data.update(
        file_in=str(padded),
        original_file_path=str(padded),
        source_identity=worker.identity(padded.stat()),
    )
    plan = worker.plan_normalization(worker.inventory_file(padded, "ffprobe"), profile)
    assert plan["classification"] == "remux"
    assert "trailing_zero_padding" in plan["warnings"]
    assert plan["trailing_zero_bytes"] == 928
    monkeypatch.setattr(worker, "_run", lambda *a: pytest.fail("unexpected writer"))
    with pytest.raises(ValueError, match="trailing_zero_padding: preview only"):
        worker.run_fixture_task(data, profile)
    assert padded.read_bytes() == raw and not output.exists()


def test_remux_then_metadata(job, monkeypatch):
    data, profile, source, output = job
    commands = []
    real = worker._run

    def spy(argv):
        commands.append(argv)
        real(argv)

    monkeypatch.setattr(worker, "_run", spy)
    plan, repeat = worker.run_fixture_task(data, profile)
    assert plan["classification"] == "remux" and repeat["classification"] == "noop"
    assert commands[0][commands[0].index("--track-order") + 1] == "0:0,0:1,0:3,0:2"
    assert [a[0] for a in commands] == ["mkvmerge"]
    ordered = source.with_name("ordered.mkv")
    output.rename(ordered)
    data.update(
        file_in=str(ordered),
        original_file_path=str(ordered),
        source_identity=worker.identity(ordered.stat()),
    )
    assert worker.run_fixture_task(data, profile)[1] is None
    assert len(commands) == 1 and not output.exists()
    facts = facts_for(ordered)
    facts["title"] = "Edición sintética"
    monkeypatch.setenv("LANG", "C")
    monkeypatch.setenv("LC_ALL", "C")
    original = ordered.read_bytes()
    plan, repeat = worker.run_fixture_task(data, profile, facts)
    assert repeat["desired"]["title"] == "Edición sintética"
    assert plan["classification"] == "metadata" and repeat["classification"] == "noop"
    assert commands[-1][0] == "mkvpropedit" and str(ordered) not in commands[-1]
    assert f"track:={next(iter(facts['tracks']))}" in commands[-1]
    assert ordered.read_bytes() == original and output.exists()


@pytest.mark.parametrize("partial", [False, True])
def test_regional_coverage_is_never_permission_to_remove(job, partial):
    data, profile, source, output = job
    extended = source.with_name("extended.mkv")
    latin = source.with_name("latin.srt")
    latin.write_text("1\n00:00:00,000 --> 00:00:00,500\nHi\n\n")
    if partial:
        with latin.open("a") as cues:
            cues.write("2\n00:00:00,600 --> 00:00:00,800\nMore\n\n")
    styled = source.with_name("styled.ass")
    subprocess.run(
        ["ffmpeg", "-loglevel", "error", "-i", str(latin), str(styled)], check=True
    )
    subprocess.run(
        [
            "mkvmerge",
            "-q",
            "--disable-track-statistics-tags",
            "-o",
            str(extended),
            str(source),
            "--language",
            "0:es-419",
            "--track-name",
            "0:Latino",
            str(latin),
            "--language",
            "0:ja",
            "--hearing-impaired-flag",
            "0:1",
            str(styled),
        ],
        check=True,
    )
    data.update(
        file_in=str(extended),
        original_file_path=str(extended),
        source_identity=worker.identity(extended.stat()),
    )
    original = extended.read_bytes()
    plan, repeat = worker.run_fixture_task(data, profile)
    assert extended.read_bytes() == original
    assert plan["classification"] == "remux"
    assert repeat["classification"] == "noop" and not repeat["reasons"]
    assert repeat["desired"] == plan["desired"]
    subs = plan["desired"]["tracks"][2:]
    assert [s["language_ietf"] for s in subs] == ["es-ES", "es-419", "en", "ja"]
    assert subs[-1]["codec"] == "S_TEXT/ASS"
    assert subs[-1]["flags"]["flag_hearing_impaired"]
    assert any(a["reason"] == "coverage_unverified" for a in plan["alternatives"])
    assert output.exists()


@pytest.mark.parametrize("route", ["metadata", "remux", "combined"])
def test_route_evidence(job, route, monkeypatch, tmp_path):
    """Keep the proof next to both MKVs when running with a fresh --basetemp."""
    data, profile, source, output = job
    if route == "metadata":
        worker.run_fixture_task(data, profile)
        source = tmp_path / "ordered.mkv"
        output.rename(source)
        data.update(
            file_in=str(source),
            original_file_path=str(source),
            source_identity=worker.identity(source.stat()),
        )
    facts = None if route == "remux" else facts_for(source)
    versions = {}
    for binary in ("ffmpeg", "ffprobe", "mkvmerge", "mkvpropedit"):
        flag = "-version" if binary.startswith("ff") else "--version"
        versions[binary] = subprocess.check_output(
            [binary, flag], text=True
        ).splitlines()[0]
    commands = []
    run = subprocess.run

    def record(argv, **kwargs):
        commands.append(argv)
        return run(argv, **kwargs)

    with monkeypatch.context() as patch:
        patch.setattr(subprocess, "run", record)
        plan, repeat = worker.run_fixture_task(data, profile, facts)
    assert repeat["classification"] == "noop" and not repeat["operations"]
    assert not repeat["reasons"] and repeat["desired"] == plan["desired"]
    expected = {
        "metadata": ["mkvpropedit"],
        "remux": ["mkvmerge"],
        "combined": ["mkvmerge", "mkvpropedit"],
    }
    assert [a[0] for a in commands if a[0] != "ffprobe" and "-J" not in a] == expected[
        route
    ]
    original = worker.inventory_file(source, "ffprobe")
    candidate = worker.inventory_file(output, "ffprobe")
    before = worker.manifest(
        source,
        original,
        [t["before"] for t in plan["tracks"]],
        original["mkv"]["container"]["properties"].get("title", ""),
    )
    target = plan["desired"]
    after = worker.manifest(output, candidate, target["tracks"], target["title"])
    assert before == after
    evidence = dict(
        route=route,
        versions=versions,
        request=data,
        profile=profile.model_dump(),
        facts=facts,
        commands=commands,
        plan=plan,
        repeat=repeat,
        before=before,
        after=after,
        validated=True,
    )
    (tmp_path / "evidence.json").write_text(
        json.dumps(evidence, default=bytes.hex, indent=2)
    )


@pytest.mark.parametrize(
    "fault",
    [
        "warning",
        "timeout",
        "cancel",
        "space",
        "truncated",
        "wrong_uid",
        "missing_video",
        "missing_audio",
        "flag",
        "payload",
        "font",
        "chapter",
        "tag",
        "replace",
        "collision",
        "rename",
        "missing",
        "encode",
    ],
)
def test_no_invalid_publication(job, monkeypatch, fault):
    data, profile, source, output = job
    real = worker._run

    def fail(*args):
        raise OSError("injected")

    def inject(argv):
        if fault == "warning":
            raise subprocess.CalledProcessError(1, argv)
        if fault == "timeout":
            raise subprocess.TimeoutExpired(argv, 120)
        if fault == "cancel":
            raise KeyboardInterrupt
        if fault in ("missing_audio", "missing_video"):
            kind = fault.removeprefix("missing_")
            index = argv.index("--" + kind + "-tracks")
            argv[index : index + 2] = ["--no-" + kind]
            index = argv.index("--track-order") + 1
            argv[index] = argv[index].replace("0:1," if kind == "audio" else "0:0,", "")
        real(argv)
        candidate = Path(argv[argv.index("-o") + 1])
        if fault == "wrong_uid":
            real(
                [
                    "mkvpropedit",
                    str(candidate),
                    "--edit",
                    "track:s1",
                    "--set",
                    "track-uid=7",
                ]
            )
        if fault == "truncated":
            candidate.write_bytes(b"bad")
        if fault == "flag":
            real(
                [
                    "mkvpropedit",
                    str(candidate),
                    "--edit",
                    "track:s2",
                    "--set",
                    "flag-forced=0",
                ]
            )
        markers = {
            "payload": b"Hi",
            "font": b"Synthetic attachment data",
            "chapter": b"Start",
            "tag": b"Keep",
        }
        if fault in markers:
            raw = candidate.read_bytes()
            marker = markers[fault]
            assert marker in raw
            candidate.write_bytes(raw.replace(marker, b"X" * len(marker)))
        if fault == "replace":
            copy = source.with_suffix(".copy")
            shutil.copyfile(source, copy)
            copy.replace(source)
        if fault == "collision":
            output.write_bytes(b"owned by another task")

    monkeypatch.setattr(worker, "_run", inject)
    if fault == "encode":
        profile.video.skip_codecs = []
    if fault == "space":
        monkeypatch.setattr(worker.os, "posix_fallocate", fail)
    if fault == "rename":
        monkeypatch.setattr(worker, "_publish", fail)
    if fault == "missing":
        monkeypatch.setenv("PATH", "")
    if fault in ("missing_audio", "missing_video", "wrong_uid"):
        # A successful mux with lost identities must fail validation itself.
        with pytest.raises(ValueError, match="unexpected track order"):
            worker.run_fixture_task(data, profile)
    else:
        with pytest.raises(
            (ValueError, OSError, subprocess.SubprocessError, KeyboardInterrupt)
        ):
            worker.run_fixture_task(data, profile)
    if fault == "collision":
        assert output.read_bytes() == b"owned by another task"
    else:
        assert not output.exists()


def test_reject_stale_alias_and_concurrency(job):
    data, profile, source, output = job
    with source.open("rb") as locked:
        fcntl.flock(locked, fcntl.LOCK_EX)
        with pytest.raises(BlockingIOError):
            worker.run_fixture_task(data, profile)
    with pytest.raises(ValueError):
        worker.run_fixture_task(dict(data, original_file_path="upstream"), profile)
    with pytest.raises(ValueError):
        worker.run_fixture_task(dict(data, source_identity=()), profile)
    output.symlink_to(source)
    with pytest.raises(ValueError):
        worker.run_fixture_task(data, profile)


@pytest.mark.parametrize(
    "fault", ["editor_warning", "ignored_edit", "interrupted_copy"]
)
def test_failed_metadata_never_published(job, monkeypatch, fault):
    data, profile, source, output = job
    worker.run_fixture_task(data, profile)
    ordered = source.with_name("sorted.mkv")
    output.rename(ordered)
    data.update(
        file_in=str(ordered),
        original_file_path=str(ordered),
        source_identity=worker.identity(ordered.stat()),
    )
    facts = facts_for(ordered)
    original = ordered.read_bytes()

    def editor(argv):
        assert argv[0] == "mkvpropedit" and Path(argv[1]).read_bytes() == original
        assert not Path(argv[1]).samefile(ordered)
        if fault == "editor_warning":
            raise subprocess.CalledProcessError(1, argv)

    monkeypatch.setattr(worker, "_run", editor)
    if fault == "interrupted_copy":
        real = worker.os.posix_fallocate

        def interrupt(fd, offset, length):
            real(fd, offset, length)
            worker.os.write(fd, b"partial")
            raise InterruptedError

        monkeypatch.setattr(worker.os, "posix_fallocate", interrupt)
    with pytest.raises((InterruptedError, ValueError, subprocess.CalledProcessError)):
        worker.run_fixture_task(data, profile, facts)
    assert ordered.read_bytes() == original and not output.exists()


def test_host_command(job):
    data, profile, source, output = job

    def execute():
        return subprocess.run(
            [sys.executable, "-B", __file__],
            timeout=30,
            capture_output=True,
            input=json.dumps([data, profile.model_dump()]),
            text=True,
        )

    profile.video.skip_codecs = []
    failed = execute()
    assert (
        failed.returncode
        and "unsupported route" in failed.stderr
        and not output.exists()
    )
    profile.video.skip_codecs = ["h264"]
    success = execute()
    assert success.returncode == 0, success.stderr
    assert output.exists() and json.loads(success.stdout)[1]["classification"] == "noop"


if __name__ == "__main__":
    # Single bounded command used only by the host double, never by plugin.py.
    request, config = json.load(sys.stdin)
    request["source_identity"] = tuple(request["source_identity"])
    print(json.dumps(worker.run_fixture_task(request, ProfileConfig(**config))))
