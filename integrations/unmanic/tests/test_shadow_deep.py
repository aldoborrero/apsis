import json
import os
from collections import Counter
from types import SimpleNamespace

import pytest
from test_ugiat_report import setup, warm

import shadow_deep as deep
from _engine import ugiat as u


@pytest.mark.parametrize(
    "scores,expected",
    [
        ([0.99, 0.99], "inconclusive"),
        ([0.1, 0.85, 0.85, 0.9], "es_ES"),
        ([0.9, 0.15, 0.15, 0.1], "es_LATAM"),
        ([0.99, 0.99, 0.1], "inconclusive"),
        ([0.65] * 10, "inconclusive"),
    ],
)
def test_frozen_policy(scores, expected):
    assert deep.classify(scores) == expected


def test_no_truncation_or_legacy_change():
    raw = b"1\n00:00:00,000 --> 00:00:03,000\n" + b"palabra " * 900
    assert len(deep.ev.dialogue(raw.decode(), 0, 10)) == 3000
    lines = deep.chunks(raw)
    assert len(lines) == 4 and sum(len(s.split()) for s in lines) == 900


def test_shadow_join_authenticated_fallback_only(tmp_path, monkeypatch):
    case = setup(tmp_path)
    path, inv, profile = case
    files = warm(case, {44: [0.8, 0.2, 0.9]})
    fast = {p: p.read_bytes() for p in files.values()}
    profile.normalization.mode = "shadow"
    cfg = SimpleNamespace(profiles={"test": profile})
    config = profile.normalization.ugiat
    state = tmp_path / "state"
    out = tmp_path / "deep"
    for folder in (state, out):
        folder.mkdir(mode=0o700)
    refs = [deep.shadow.digest(f.name) for f in files.values()]
    with deep.shadow.database(state, True) as (db, _):
        db.execute(
            "INSERT INTO files(path_id,library,profile,refs) VALUES(?,?,?,?)",
            ("id", "lib", "test", json.dumps(refs)),
        )
        db.commit()
    (state / deep.shadow.DB).chmod(0o600)
    summary, pending = deep.targets(state, cfg, out)
    assert summary["lib"] == {"fast_es_ES": 1, "pending": 1}

    def extract(fd, indices, *args, **kwargs):
        assert indices == [0] and kwargs["full"]  # UID 44 in reversed FFprobe order
        return [b"1\n00:00:00,000 --> 00:00:02,000\n" + b"palabra " * 700]

    monkeypatch.setattr(deep.shadow, "inventory_file", lambda *a, **kw: inv)
    monkeypatch.setattr(deep.ev, "extract", extract)
    monkeypatch.setattr(
        deep.ev, "predict", lambda model, lines: [{"es_ES": 0.01} for _ in lines]
    )
    parent = os.open(tmp_path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        deep.process(
            path,
            parent,
            inv["source_identity"],
            config,
            pending["id"],
            parent,
            u.identity(os.fstat(parent)),
            Counter(),
        )
    finally:
        os.close(parent)
    summary, pending = deep.targets(state, cfg, out)
    assert not pending and summary["lib"] == {"fast_es_ES": 1, "deep_es_LATAM": 1}
    assert all(f.read_bytes() == raw for f, raw in fast.items())
    (hint,) = out.iterdir()
    data = hint.read_bytes()
    assert b"palabra" not in data
    hint.write_bytes(data.replace(b"es_LATAM", b"es_ES"))
    with pytest.raises(u.Failure, match="invalid_deep_mac"):
        deep.targets(state, cfg, out)
