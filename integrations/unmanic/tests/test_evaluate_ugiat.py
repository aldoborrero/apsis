"""Synthetic CPU-only evaluator tests. No network, external model or media library."""

import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import evaluate_ugiat as ev  # noqa: E402


def test_dialogue_pre_roll_truncation_and_model_normalization():
    srt = (
        "1\n00:00:00,000 --> 00:00:06,000\noutside\n\n"
        "2\n00:00:04,000 --> 00:00:05,000\n<i>Él</i> habló\\ncon\\Nmás\n"
        "{\\an8}gente www.test.net http://example.org/a x@y.org ABC 123 foo_bar\n\n"
        "3\n00:00:06,000 --> 00:00:08,000\nexcluded\n"
    )
    text = ev.dialogue(srt, 4, 2)
    assert ev.normalize(text) == ["habló", "con", "más", "gente", "foo", "bar"]
    assert (
        len(ev.dialogue("1\n00:00:00,000 --> 00:00:01,000\n" + "ñ" * 3100, 0, 1))
        == 3000
    )
    with pytest.raises(ev.Failure):
        ev.dialogue("unexpected private text", 0, 5)


@pytest.mark.parametrize("duration", [4, 9.5, 120, 1800, 86400])
def test_windows(duration):
    spans = ev.windows(duration, 180)
    assert len(spans) == 3
    assert all(
        0 <= start and 0 < width <= 180 and start + width <= duration
        for start, width in spans
    )
    assert all(
        start + width <= next_start
        for (start, width), (next_start, _) in zip(spans, spans[1:])
    )


def test_blind_schema_requires_unique_relative_indices_and_no_labels():
    row = dict(row=1, path="/synthetic.mkv", sig=[1, 2, 3], indices=[0, 3])
    assert ev.validate_row(row) == row
    for invalid in (
        dict(row, label="es_ES"),
        dict(row, indices=[0, 0]),
        dict(row, indices=[-1]),
        dict(row, indices=[True]),
        dict(row, sig=[1, 2]),
        dict(row, path="relative"),
    ):
        with pytest.raises(ev.Failure, match="invalid_row"):
            ev.validate_row(invalid)


def test_internal_srt_paragraphs_preserve_cue_assignment():
    srt = (
        "1\n00:10:16,100 --> 00:10:17,100\npre\n\nroll\n\n"
        "2\n00:10:17,000 --> 00:10:18,000\nuno\n\n" + "a" * 67 + "\n\ndos\n\n"
        "3\n00:10:18,000 --> 00:10:19,000\ntres\n\n"
    ).replace("\n", "\r\n")
    assert ev.dialogue(srt, 617, 1).split() == ["uno", "a" * 67, "dos"]
    assert ev.dialogue(srt, 618, 1) == "tres"
    assert ev.dialogue("", 617, 1) == ""


@pytest.mark.parametrize(
    "bad",
    [
        "orphan\n\n1\n00:00:00,000 --> 00:00:01,000\ntext",
        "1\n00:00:00,000 --> 00:00:01,000\ntext\n\norphan",
        "1\n00:00:00,000 --> bad\ntext",
        "1\n00:60:00,000 --> 00:61:00,000\ntext",
        "1\n00:00:01,000 --> 00:00:00,000\ntext",
        "1\n00:00:00,000 --> 00:00:01,000 extra\ntext",
        "1\n00:00:00,000 --> 00:00:01,000\n\norphan",
        "1\n00:00:00,000 --> 00:00:01,000\ntext\n\n3\n00:00:01,000 --> 00:00:02,000\nnext",
        "1\n00:00:00,000 --> 00:00:01,000\ntext\n2\n00:00:01,000 --> 00:00:02,000\nnext",
    ],
)
def test_invalid_srt_boundaries(bad):
    with pytest.raises(ev.Failure, match="invalid_srt"):
        ev.dialogue(bad, 0, 10)


@pytest.mark.parametrize(
    "fragment",
    ["2", "2\nbad\ntext", "invalid --> time", "00:00:01,000 -> 00:00:02,000\ntext"],
)
def test_malformed_headers_not_treated_as_continuations(fragment):
    srt = (
        "1\n00:00:00,000 --> 00:00:01,000\ntext\n\n"
        + fragment
        + "\n\n2\n00:00:01,000 --> 00:00:02,000\nnext"
    )
    with pytest.raises(ev.Failure, match="invalid_srt"):
        ev.dialogue(srt, 0, 10)


def test_fasttext_epsilon_and_reverse_order(monkeypatch):
    raw = "__label__es_ES 1.00001 __label__es_LATAM 1.00004e-05\n__label__es_LATAM 0.88 __label__es_ES 0.12\n"
    monkeypatch.setattr(ev, "tool", lambda *a, **k: [raw])
    a, b = ev.predict(3, ["x", "y"])
    assert sum(a.values()) == pytest.approx(1) and 0.999 < a["es_ES"] < 1
    assert b == {"es_LATAM": 0.88, "es_ES": 0.12}


@pytest.mark.parametrize(
    "output",
    [
        "__label__es_ES nan __label__es_LATAM 1",
        "__label__es_ES inf __label__es_LATAM 0",
        "__label__es_ES 0.1 __label__es_ES 0.9",
        "__label__es_ES 0.1 __label__es_MX 0.9",
        "__label__es_ES 0.1 __label__es_LATAM 0.1",
        "__label__es_ES -0.01 __label__es_LATAM 1.01",
        "__label__es_ES 1.0001 __label__es_LATAM 0",
        "",
    ],
)
def test_reject_bad_scores(monkeypatch, output):
    monkeypatch.setattr(ev, "tool", lambda *a, **k: [output])
    with pytest.raises(ev.Failure):
        ev.predict(3, ["x"])


@pytest.mark.parametrize(
    "values,result",
    [
        ([0.99, None, None], (None, "insufficient")),
        ([0.9, 0.2, 0.9], (None, "discordant")),
        ([0.99, 0.61, 0.92], (None, "weak")),
        ([0.84, None, 0.9], ("es_ES", "agreement")),
        ([0.02, 0.04, 0.05], ("es_LATAM", "agreement")),
    ],
)
def test_aggregation(values, result):
    items = [
        dict(probabilities=None if x is None else dict(es_ES=x, es_LATAM=1 - x))
        for x in values
    ]
    assert ev.aggregate(items) == result


@pytest.fixture
def batch(tmp_path, monkeypatch):
    if not shutil.which("ffmpeg") or not shutil.which("ffprobe"):
        pytest.skip("real CPU fixture requires FFmpeg")
    # Synthetic SRT input stays on a pipe. Subtitle zero deliberately isn't Spanish.
    raw = "".join(
        f"{i}\n00:00:{i:02d},000 --> 00:00:{i:02d},700\nprivado vosotros tenéis podéis hoy {i}\n\n"
        for i in range(1, 59)
    )
    movie = tmp_path / "fixture-private.mkv"
    subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=size=16x16:rate=1:duration=60",
            "-f",
            "srt",
            "-i",
            "pipe:0",
            "-map",
            "0:v",
            "-map",
            "1:s",
            "-map",
            "1:s",
            "-map",
            "1:s",
            "-c:v",
            "libx264",
            "-g",
            "8",
            "-threads",
            "1",
            "-c:s",
            "srt",
            "-c:s:2",
            "ass",
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:1",
            "language=spa",
            "-metadata:s:s:2",
            "language=spa",
            str(movie),
        ],
        check=True,
        input=raw.encode(),
        timeout=20,
    )
    row = dict(row=12, path=str(movie), sig=ev.signature(movie.stat()), indices=[1, 2])
    sample = tmp_path / "sample.jsonl"
    sample.write_text(json.dumps(row) + "\n")
    model = tmp_path / "model-double"
    model.write_bytes(b"fake-test-model")
    monkeypatch.setattr(
        ev.ugiat, "MODEL_SHA", hashlib.sha256(model.read_bytes()).hexdigest()
    )
    cache = tmp_path / "cache"
    args = [
        "--model",
        str(model),
        "--sample",
        str(sample),
        "--window-seconds",
        "8",
        "--cache-dir",
        str(cache),
    ]
    monkeypatch.setenv("PATH", str(tmp_path) + os.pathsep + os.environ["PATH"])
    # Real process and pipes, fake model. Check only normalized token sequences arrive.
    fake = tmp_path / "fasttext"
    fake.write_text(
        f"#!{sys.executable}\n"
        + """import sys
assert sys.argv[1] == "predict-prob" and sys.argv[3:] == ["-", "2"]
assert open(sys.argv[2],"rb").read() == b"fake-test-model"
for line in sys.stdin:
    assert line.split() == ["privado", "vosotros", "tenéis", "podéis", "hoy"] * 8
    print("__label__es_ES 1.00001 __label__es_LATAM 1.00004e-05")
"""
    )
    fake.chmod(0o700)
    return row, args, sample, movie, cache


def reports(capsys):
    output = capsys.readouterr()
    assert (
        not output.err
        and "privado" not in output.out
        and "fixture-private" not in output.out
    )
    return [json.loads(line) for line in output.out.splitlines()]


def test_cli_real_windows_and_safe_cache(batch, monkeypatch, capsys):
    row, args, sample, movie, cache = batch
    sample.write_text(
        json.dumps(dict(row, row=11, indices=[0])) + "\n" + json.dumps(row) + "\n"
    )
    commands = []
    real = ev.tool

    def record(argv, **kwargs):
        commands.append(argv)
        return real(argv, **kwargs)

    monkeypatch.setattr(ev, "tool", record)
    assert ev.main(args) == 1
    bad, a, b = reports(capsys)
    assert bad == dict(row=11, index=0, status="error", error="not_spanish")
    assert [a["index"], b["index"]] == [1, 2]
    for result in (a, b):
        assert (
            result["status"] == "ok"
            and result["prediction"] == "es_ES"
            and not result["cache_hit"]
        )
        assert result["baseline"]["hint"] == "es-es"
        assert [x["tokens"] for x in result["windows"]] == [40, 40, 40]
    assert sum(cmd[0] == "fasttext" for cmd in commands) == 1
    ff = [cmd for cmd in commands if cmd[0] == "ffmpeg"]
    assert len(ff) == 3
    assert all(
        cmd.index("-ss") < cmd.index("-i")
        and "-nostdin" in cmd
        and "0:s:1" in cmd
        and "0:s:2" in cmd
        for cmd in ff
    )
    assert all(
        "privado" not in str(cmd) and str(movie) not in str(cmd) for cmd in commands
    )
    files = list(cache.iterdir())
    assert len(files) == 2 and all(
        "privado" not in p.read_text()
        and str(movie) not in p.read_text()
        and p.stat().st_mode & 0o077 == 0
        for p in files
    )
    sample.write_text(json.dumps(dict(row, row=13)) + "\n")
    commands.clear()
    assert ev.main(args) == 0
    assert all(r["cache_hit"] and r["row"] == 13 for r in reports(capsys))
    assert [cmd[0] for cmd in commands] == ["ffprobe"]
    files[0].write_text('{"baseline":"privado"}')
    assert ev.main(args) == 0
    assert sum(r["cache_hit"] for r in reports(capsys)) == 1
    assert ev.signature(movie.stat()) == row["sig"]


@pytest.mark.parametrize("broken", [b"privado", b"\xff"])
def test_srt_error_is_track_local(batch, monkeypatch, capsys, broken):
    _, args, _, _, cache = batch
    real = ev.extract

    def corrupt(fd, indices, start, width):
        outputs = real(fd, indices, start, width)
        if start == 26:
            outputs[indices.index(1)] = broken
        return outputs

    monkeypatch.setattr(ev, "extract", corrupt)

    def predict(model, lines):
        assert len(lines) == 3  # not even the good first window of the invalid track
        return [dict(es_ES=0.9, es_LATAM=0.1)] * 3

    monkeypatch.setattr(ev, "predict", predict)
    assert ev.main(args) == 1
    bad, good = reports(capsys)
    assert bad == dict(row=12, index=1, status="error", error="invalid_srt")
    assert good["index"] == 2 and good["prediction"] == "es_ES"
    assert len(list(cache.iterdir())) == 1
    monkeypatch.setattr(ev, "extract", real)
    assert ev.main(args) == 0
    fixed, hit = reports(capsys)
    assert not fixed["cache_hit"] and hit["cache_hit"]


def test_authenticated_prewarm_is_not_an_unsigned_upgrade(
    batch, capsys, monkeypatch, tmp_path
):
    if not shutil.which("mkvmerge"):
        pytest.skip("authenticated inventory requires mkvmerge")
    from _engine.inventory import inventory_file

    row, args, _, movie, cache = batch
    assert ev.main(args) == 0
    reports(capsys)
    old = set(cache.iterdir())
    key = tmp_path / "secret"
    key.write_bytes(os.urandom(32))
    key.chmod(0o400)
    args += ["--cache-key-file", str(key)]
    assert ev.main(args) == 0
    assert all(not r["cache_hit"] for r in reports(capsys))
    signed = set(cache.iterdir()) - old
    assert len(signed) == 2
    inventory = inventory_file(movie, "ffprobe")
    spans, bindings = ev.ugiat.bindings(inventory, movie, 8)
    assert list(bindings) == row["indices"]
    for i, binding in bindings.items():
        path = ev.cache_path(cache, inventory["source_identity"], i, spans, 8, binding)
        assert path in signed
        result = ev.ugiat.signed_entry(path, spans, key.read_bytes())
        assert ev.aggregate(result["windows"]) == ("es_ES", "agreement")
        assert "privado" not in path.read_text() and str(movie) not in path.read_text()
    monkeypatch.setattr(ev, "extract", lambda *a: pytest.fail("unexpected extraction"))
    assert ev.main(args) == 0
    assert all(r["cache_hit"] for r in reports(capsys))


@pytest.mark.parametrize("ambiguous", ["audio", "english", "target"])
def test_signed_prewarm_with_other_ambiguous_streams(
    batch, capsys, tmp_path, monkeypatch, ambiguous
):
    if not shutil.which("mkvmerge"):
        pytest.skip("authenticated inventory requires mkvmerge")
    from _engine.inventory import inventory_file

    row, args, sample, movie, cache = batch
    key = tmp_path / "key"
    key.write_bytes(os.urandom(32))
    key.chmod(0o400)
    cache.mkdir(mode=0o700)
    args += ["--cache-key-file", str(key)]
    mux = tmp_path / "mux.mkv"
    cmd = ["ffmpeg", "-nostdin", "-v", "error", "-i", str(movie)]
    if ambiguous == "audio":
        cmd += ["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo:d=60"]
    cmd += ["-map", "0:v:0"]
    if ambiguous == "audio":
        cmd += ["-map", "1:a:0", "-map", "1:a:0", "-metadata:s:a", "language=spa"]
    subs = {"audio": [0, 1, 2], "english": [0, 0, 1, 2], "target": [0, 1, 1]}[ambiguous]
    for i in subs:
        cmd += ["-map", f"0:s:{i}"]
    subprocess.run(
        cmd + ["-c:v", "copy", "-c:a", "ac3", "-c:s", "copy", str(mux)],
        check=True,
        timeout=20,
    )
    indices = [len(subs) - 2, len(subs) - 1]
    row.update(path=str(mux), sig=ev.signature(mux.stat()), indices=indices)
    sample.write_text(json.dumps(row) + "\n")
    src = inventory_file(mux, "ffprobe")
    assert src["blockers"] == ["unproven_stream_mapping"]

    def forbidden(*args):
        pytest.fail("unexpected extraction")

    if ambiguous == "target":
        monkeypatch.setattr(ev, "extract", forbidden)
        assert ev.main(args) == 1
        assert all(r["error"] == "ambiguous_subtitle" for r in reports(capsys))
        assert not list(cache.iterdir())
        return
    assert ev.main(args) == 0
    rows = reports(capsys)
    assert [r["index"] for r in rows] == indices
    assert all(
        r["mapping_scope"] == "subtitle_only"
        and r["inventory_blockers"] == src["blockers"]
        and not r["cache_hit"]
        for r in rows
    )
    spans, bindings = ev.ugiat.bindings(src, mux, 8)
    assert list(bindings) == indices
    for i, binding in bindings.items():
        assert (
            binding[1]
            == src["mapping"][binding[0]]
            == i + (3 if ambiguous == "audio" else 1)
        )
        path = ev.cache_path(cache, src["source_identity"], i, spans, 8, binding)
        assert ev.ugiat.signed_entry(path, spans, key.read_bytes())["windows"]
    monkeypatch.setattr(ev, "extract", forbidden)
    assert ev.main(args) == 0
    assert all(r["cache_hit"] for r in reports(capsys))
    assert src["blockers"] == ["unproven_stream_mapping"]


def test_signed_cache_key_does_not_depend_on_container_diagnostics(tmp_path):
    path = ev.cache_path(
        tmp_path,
        [1, 2, 3, 4, 5],
        2,
        ev.windows(2100, 180),
        180,
        [72, 5, "subrip", "spa", "es-ES", "Full"],
    )
    assert (
        path.name
        == "896d95a1885e06d58fa324e54d84ffc1a63032162b43df2cd54817aedd91a9c3.json"
    )


def test_cache_invalidation(monkeypatch, tmp_path):
    params = [tmp_path, [1, 2, 3, 4, 5], 1, [(1, 2)], 10]
    initial = ev.cache_path(*params)
    for i, value in enumerate(([1, 2, 3, 4, 6], 2, [(2, 2)], 11), 1):
        modified = params.copy()
        modified[i] = value
        assert ev.cache_path(*modified) != initial
    for key in ("POLICY", "MODEL_SHA", "MODEL_REV", "MIN_SCORE"):
        with monkeypatch.context() as patch:
            patch.setattr(ev.ugiat, key, "changed")
            assert ev.cache_path(*params) != initial


def test_insufficient_tokens_without_model_process(batch, capsys, monkeypatch):
    _, args, _, _, _ = batch
    monkeypatch.setattr(
        ev, "predict", lambda *a: pytest.fail("short window passed to model")
    )
    assert ev.main(args + ["--window-seconds", "1"]) == 0
    for report in reports(capsys):
        assert report["reason"] == "insufficient" and report["prediction"] is None
        assert report["baseline"]["hint"] is None
        assert all(w["probabilities"] is None for w in report["windows"])


@pytest.mark.parametrize(
    "problem",
    [
        "stale",
        "replace",
        "symlink",
        "model",
        "unsafe_cache",
        "bad_prediction",
        "missing_index",
    ],
)
def test_fail_closed(batch, monkeypatch, capsys, problem):
    row, args, sample, movie, cache = batch
    if problem == "stale":
        row["sig"][2] -= 1
    if problem == "symlink":
        link = movie.with_suffix(".alias")
        link.symlink_to(movie)
        row["path"] = str(link)
    if problem == "replace":

        def replace(model, lines):
            movie.rename(movie.with_suffix(".old"))
            movie.touch()
            return [dict(es_ES=0.9, es_LATAM=0.1)] * len(lines)

        monkeypatch.setattr(ev, "predict", replace)
    if problem == "bad_prediction":

        def fail(*args):
            raise ValueError("privado")

        monkeypatch.setattr(ev, "predict", fail)
    if problem == "missing_index":
        row["indices"] = [4]
    if problem == "model":
        monkeypatch.setattr(ev.ugiat, "MODEL_SHA", "0" * 64)
    if problem == "unsafe_cache":
        cache.mkdir()
        cache.chmod(0o755)
    sample.write_text(json.dumps(row) + "\n")
    if problem in ("model", "unsafe_cache"):
        assert ev.main(args) == 2
        assert capsys.readouterr().err.strip() in ("model_hash", "unsafe_cache")
    else:
        assert ev.main(args) == 1
        assert all(r["status"] == "error" for r in reports(capsys))
    assert not list(cache.iterdir())


@pytest.mark.parametrize(
    "duration,codec,reason",
    [
        ("nan", "subrip", "bad_duration"),
        ("0", "ass", "bad_duration"),
        ("15", "hdmv_pgs_subtitle", "unsupported_codec"),
    ],
)
def test_probe_rejects_bad_streams(monkeypatch, duration, codec, reason):
    raw = json.dumps(
        dict(
            format={"duration": duration},
            streams=[{"codec_name": codec, "tags": {"language": "spa"}}],
        )
    )
    monkeypatch.setattr(ev, "tool", lambda *args, **kw: [raw])
    with pytest.raises(ev.Failure, match=reason):
        ev.probe(5, [0])


def test_deadline_and_size(tmp_path):
    with (tmp_path / "dummy").open("wb") as source:
        with pytest.raises(ev.Failure, match="output_limit"):
            ev.tool(
                [sys.executable, "-c", 'print("x" * 10000)'],
                source=source.fileno(),
                limit=32,
            )
        with pytest.raises(ev.Failure, match="tool_timeout"):
            ev.tool(
                [sys.executable, "-c", "while True: pass"],
                source=source.fileno(),
                timeout=0.1,
            )
