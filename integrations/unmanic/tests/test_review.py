"""Synthetic metadata and optional text evidence; no library input."""

import json
import os
import subprocess
from copy import deepcopy
from types import SimpleNamespace

import pytest
from test_normalization import fixture, profile, track

from _engine import cache_worker, inventory
from _engine.normalization import plan_normalization
from _engine.review import language_evidence, spanish_text_hint
from summarize_patterns import summarize


@pytest.mark.parametrize(
    "iso,tag,expected",
    [
        ("fre", "fr", "fr"),
        ("fra", "fr-CA", "fr"),
        ("por", "pt-BR", "pt"),
        ("chi", "zh-Hant", "zh"),
        ("zho", "zh-Hans", "zh"),
        ("ger", "de", "de"),
        ("deu", "de-DE", "de"),
        ("dut", "nl", "nl"),
        ("rum", "ro", "ro"),
        ("fre", "pt", "conflict"),
        ("eng", "es-419", "conflict"),
        ("und", "und", "und"),
        ("und", None, "und"),
        ("spa", "und", "und"),
    ],
)
def test_iso_aliases_do_not_rewrite_headers(iso, tag, expected):
    source = fixture(track(2, iso, tag))
    plan = plan_normalization(source, profile())
    item = plan["tracks"][1]
    assert item["evidence"]["language"] == expected
    assert item["before"] == item["after"]
    assert not plan["operations"]


def test_aliases_cannot_resolve_ambiguous_mapping():
    source = fixture(track(2, "fre", "fr"))
    source["ffprobe"]["streams"][0]["tags"]["language"] = "fra"
    assert not inventory.assemble(source["mkv"], source["ffprobe"], source["headers"])[
        "blockers"
    ]
    assert (
        "unproven_stream_mapping"
        in fixture(track(2, "fre"), track(3, "fra"))["blockers"]
    )


@pytest.mark.parametrize(
    "title,hint",
    [
        ("European", "es-es"),
        ("Spain", "es-es"),
        ("Spanish (Spain)", "es-es"),
        ("es-ES--forced--", "es-es"),
        ("es-419--forced--", "es-419"),
        ("Latin American", "es-419"),
        ("Latin America", "es-419"),
        ("Español (Latinoamericano)", "es-419"),
    ],
)
def test_hints_never_promote_to_explicit_region(title, hint):
    source = fixture(track(2, "eng"), track(3, "spa", "es", track_name=title))
    plan = plan_normalization(source, profile())
    evidence = plan["tracks"][2]["evidence"]
    assert evidence["region_hints"] == [hint] and evidence["region_tag"] is None
    assert evidence["language"] == "es" and not plan["operations"]
    assert not plan["alternatives"]
    assert not language_evidence({"language": "und", "track_name": title})[
        "region_hints"
    ]


def test_conflicts_and_non_spanish_context():
    for tag, title in (
        ("es-419", "European"),
        ("es-ES", "Latin America"),
        ("es", "Spain / Latino"),
    ):
        result = language_evidence(
            dict(language="spa", language_ietf=tag, track_name=title)
        )
        assert result["language"] == "conflict"
    for title in ("European", "Spain", "Latin American"):
        result = language_evidence(
            dict(language="por", language_ietf="pt-PT", track_name=title)
        )
        assert result == dict(language="pt", region_tag=None, region_hints=[])


@pytest.mark.parametrize(
    "title,flags,difference",
    [
        ("es-ES--forced--", {}, "forced:title_only"),
        ("Full", {"forced_track": True}, "forced:flag_only"),
        ("SDH", {}, "sdh:title_only"),
        ("", {"flag_hearing_impaired": True}, "sdh:flag_only"),
        ("Signs & Songs", {}, "signs:title_only"),
        ("Audio Description", {}, "visual_impaired:title_only"),
        ("Text descriptions", {}, "description:title_only"),
    ],
)
def test_role_differences_are_not_fixes_or_equivalence(title, flags, difference):
    source = fixture(
        track(2, "spa", "es-ES", track_name=title, **flags),
        track(3, "spa", "es-419", track_name="Latino"),
    )
    plan = plan_normalization(source, profile())
    assert difference in plan["tracks"][1]["evidence"]["role_differences"]
    assert "role_review:2" in plan["warnings"]
    assert not plan["alternatives"][0]["possible_pairs"]
    assert not plan["operations"] and all(
        t["before"] == t["after"] for t in plan["tracks"]
    )


@pytest.mark.parametrize(
    "texts,hint,reason",
    [
        ([], None, "insufficient"),
        (["Vos vos vos vos"], None, "insufficient"),
        (["¿Vosotros tenéis?", "¿Podéis?"], "es-es", "lexical_only"),
        (["¿Vos tenés?", "¿Querés?"], "es-419", "lexical_only"),
        (["Vosotros tenéis, podéis; vos"], None, "mixed"),
    ],
)
def test_abstention(texts, hint, reason):
    result = spanish_text_hint(texts)
    assert (result["hint"], result["reason"]) == (hint, reason)
    assert all(text not in json.dumps(result) for text in texts)


def test_duplicate_review_never_changes_decisions_or_exposes_text():
    source = fixture(
        track(2, "spa", "es-ES", codec="S_TEXT/ASS", forced_track=True),
        track(3, "spa", "es-419", codec="S_TEXT/UTF8", track_name="SDH"),
        track(4, "und"),
        track(5, "spa", kind="audio", codec="A_AC3"),
    )
    plan = plan_normalization(source, profile())
    unverified = plan["duplicate_review"]
    assert len(unverified["pairs"]) == 1 and not unverified["text_hints"]
    pair = unverified["pairs"][0]
    assert pair["uids"] == [2, 3] and pair["action"] == "keep_both"
    assert all(pair[k] == "different" for k in ("format", "region", "role_signals"))
    assert all(
        pair[k] == "unknown"
        for k in ("edition", "cue_text", "cue_intervals", "time_coverage")
    )
    samples = {
        2: dict(
            edition="edition-A",
            complete=True,
            cues=[(0, 200, "Vosotros tenéis, podéis")],
        ),
        3: dict(
            edition="edition-B",
            complete=True,
            cues=[(0, 100, "Uno"), (100, 200, "Dos")],
        ),
    }
    original = deepcopy(samples)
    reviewed = plan_normalization(source, profile(), review_samples=samples)
    assert samples == original
    assert "Vosotros" not in json.dumps(reviewed) and "edition-A" not in json.dumps(
        reviewed
    )
    report = reviewed.pop("duplicate_review")
    plan.pop("duplicate_review")
    assert reviewed == plan
    assert report["text_hints"][2]["hint"] == "es-es"
    pair = report["pairs"][0]
    assert pair["time_coverage"] == "same" and pair["semantic_coverage"] == "unverified"
    assert all(pair[k] == "different" for k in ("edition", "cue_text", "cue_intervals"))
    assert pair["action"] == "keep_both"


@pytest.mark.parametrize(
    "complete,second,text,timing",
    [
        (True, [(0, 100, "A")], "same", "same"),
        (True, [(0, 100, "B")], "different", "same"),
        (True, [(1, 101, "A")], "same", "different"),
        (False, [(0, 100, "A")], "unknown", "unknown"),
        (True, [(100, 0, "A")], "unknown", "unknown"),
    ],
)
def test_text_and_timing_independent(complete, second, text, timing):
    source = fixture(track(2, "spa", track_name="A"), track(3, "spa", track_name="B"))
    samples = {
        2: dict(complete=True, cues=[(0, 100, "A")]),
        3: dict(complete=complete, cues=second),
    }
    plan = plan_normalization(source, profile(), review_samples=samples)
    pair = plan["duplicate_review"]["pairs"][0]
    assert pair["cue_text"] == text and pair["time_coverage"] == timing
    assert pair["action"] == "keep_both" and not plan["operations"]


def test_pair_bound_and_bitmap_abstention():
    source = fixture(
        *(track(i, "spa", codec="S_HDMV/PGS", track_name=str(i)) for i in range(2, 18))
    )
    samples = {
        i: dict(complete=True, cues=[(0, 100, "Vosotros tenéis podéis")])
        for i in range(2, 18)
    }
    report = plan_normalization(source, profile(), review_samples=samples)[
        "duplicate_review"
    ]
    assert report["truncated"] and len(report["pairs"]) == 100
    assert not report["text_hints"] and all(
        p["cue_text"] == "unknown" for p in report["pairs"]
    )


def test_tools_use_private_utf8_environment(monkeypatch):
    monkeypatch.setenv("LANG", "C")
    monkeypatch.setenv("LC_ALL", "C")
    monkeypatch.setenv("FFREPORT", "test")
    before = os.environ.copy()

    def run(argv, **kwargs):
        env = kwargs["env"]
        assert env["LANG"] == env["LC_ALL"] == "C.UTF-8" and "FFREPORT" not in env
        return SimpleNamespace(stdout='{"title":"Acentuación"}'.encode(), stderr=b"")

    monkeypatch.setattr(subprocess, "run", run)
    assert inventory._probe(["mkvmerge"]) == {"title": "Acentuación"}
    cache_worker._run(["mkvpropedit"])
    assert os.environ == before


def test_pattern_weights_ignore_prior_labels():
    result = summarize(
        [
            dict(
                fields=["conflict", "fre", "fr", "", False, False, False, "S_TEXT/ASS"],
                count=9,
            ),
            dict(
                fields=["en", "eng", "es", "", False, False, False, "S_TEXT/ASS"],
                count=2,
            ),
        ]
    )
    assert result["variants"] == {"total": 2, "conflict": 1}
    assert result["weighted_tracks"] == {"total": 11, "conflict": 2}
