"""Synthetic inputs only. The comparison cannot change the real plan."""

import json
import shutil
from copy import deepcopy

import pytest
from test_cache_worker import job  # noqa: F401
from test_normalization import fixture, profile, track
from test_shadow import inputs, run

import shadow_scan as shadow
from _engine.normalization import plan_normalization
from _engine.policy_report import compare_policy, policy_counts
from _engine.track_policy import decide_tracks


def compare(*tracks, content="movie", hints=None, blocked=False):
    inv = fixture(*tracks)
    if blocked:
        inv["blockers"].append("unproven_stream_mapping")
    cfg = profile(content)
    plan = plan_normalization(inv, cfg)
    before = deepcopy((inv, plan, cfg))
    result = compare_policy("/example.mkv", inv, cfg, plan, hints)
    assert (inv, plan, cfg) == before
    assert {t["uid"] for t in plan["desired"]["tracks"]} == {
        1,
        *(t["properties"]["uid"] for t in tracks),
    }
    return {row["proposal"]["uid"]: row for row in result["tracks"]}


@pytest.mark.parametrize(
    "content,action",
    [("movie", "propose_removal"), ("tv", "propose_removal"), ("anime", "keep")],
)
def test_library_policy(content, action):
    rows = compare(
        track(2, "eng"),
        track(3, "jpn", default_track=False),
        track(4, "fre", default_track=False),
        content=content,
    )
    assert rows[3]["proposal"]["action"] == action
    assert rows[4]["proposal"]["action"] == "propose_removal"
    assert rows[2]["proposal"]["name"] == "Inglés"
    assert rows[2]["proposal"]["language_ietf"] == "en"


@pytest.mark.parametrize(
    "fields",
    [
        {"forced_track": True},
        {"flag_hearing_impaired": True},
        {"flag_original": True},
        {"track_name": "Songs"},
        {"track_name": "Forced"},
        {"enabled_track": False},
        {"codec": "S_HDMV/PGS"},
        {"codec": "S_TEXT/ASS"},
    ],
)
def test_protect_specials(fields):
    row = compare(track(2, "eng"), track(3, "fre", default_track=False, **fields))[3]
    assert row["proposal"]["action"] == "review"


def test_keep_last_unknown_conflicts_and_no_collective_removal():
    rows = compare(
        track(2, "fre", default_track=False),
        track(3, "jpn", default_track=False),
        track(4, "und"),
        track(5, "spa", "en"),
    )
    assert all(t["proposal"]["action"] == "review" for t in rows.values())
    assert (
        compare(track(2, "eng"), track(3, "fre", default_track=True))[3]["proposal"][
            "action"
        ]
        == "review"
    )
    assert (
        compare(
            track(2, "eng", forced_track=True), track(3, "fre", default_track=False)
        )[3]["proposal"]["action"]
        == "review"
    )


def test_spanish_does_not_invent_region_or_use_predictions_as_proof():
    hints = {"tracks": [{"uid": 2, "prediction": "es_ES"}]}
    rows = compare(
        track(2, "spa", track_name="Spanish"), track(3, "spa", "es-419"), hints=hints
    )
    assert rows[2]["fast_hint"] == "es_ES"
    assert rows[2]["proposal"]["language_ietf"] is None
    assert rows[2]["proposal"]["name"] is None
    assert rows[3]["proposal"]["name"] == "Español Latino"
    assert rows[3]["proposal"]["action"] == "keep"
    proposed = compare(track(2, "spa", "es", track_name="Spanish (Spain)"))[2][
        "proposal"
    ]
    assert (
        proposed["language_ietf"] == "es-ES"
        and proposed["name"] == "Español"
        and proposed["action"] == "review"
    )
    assert compare(track(2, "spa", "es-MX"))[2]["proposal"]["language_ietf"] is None
    assert (
        compare(track(2, "spa", "es-MX", track_name="Castellano"))[2]["proposal"][
            "name"
        ]
        is None
    )


def test_no_duplicate_deletion_no_destructive_title_collision():
    rows = compare(
        track(2, "spa", "es-ES", track_name="Spain A"),
        track(3, "spa", "es-ES", track_name="Spain B"),
        track(4, "spa", "es-419"),
    )
    for i in [2, 3]:
        assert "name_collision" in rows[i]["proposal"]["reasons"]
        assert not rows[i]["proposal"]["name"]
    assert "regional_fallback" in rows[4]["proposal"]["reasons"]


def test_flags_without_guessing_and_legacy_comparison():
    inv = fixture(
        track(2, "spa", "es-ES", forced_track=True),
        track(3, "eng", flag_hearing_impaired=True),
        track(4, "spa", "es-419", track_name="Spanish CC", flag_hearing_impaired=True),
    )
    cfg = profile()
    cfg.subtitles.keep_languages = ["spa", "eng"]
    plan = plan_normalization(inv, cfg)
    result = compare_policy("/example.mkv", inv, cfg, plan)
    assert [r["proposal"]["name"] for r in result["tracks"]] == [
        "Español (Forzados)",
        "Inglés (SDH)",
        "Español Latino (CC)",
    ]
    counts = policy_counts(result)
    assert counts["legacy_changes"]["subtitles_reset_forced_track"] == 1
    assert counts["legacy_changes"]["subtitles_reset_flag_hearing_impaired"] == 2
    assert counts["legacy_changes"]["subtitles_region_at_risk"] == 2
    assert "Spanish CC" not in json.dumps(counts)


def test_audio_layout_not_channel_count_and_nonpreferred_kept():
    inv = fixture(
        track(2, "spa", "es-ES", kind="audio", codec="A_EAC3", audio_channels=6),
        track(3, "fre", kind="audio", codec="A_AC3", audio_channels=2),
    )
    plan = plan_normalization(inv, profile())
    streams = {s["index"]: s for s in inv["ffprobe"]["streams"]}
    assert decide_tracks(plan, "movie", streams)[0].name is None
    streams[202]["channel_layout"] = "5.1(side)"
    a, b = decide_tracks(plan, "movie", streams)
    assert a.name == "Español (E-AC-3 5.1)" and b.action == "keep"
    assert not any(d.action == "propose_removal" for d in (a, b))


def test_normalized_labels_are_stable():
    rows = compare(
        track(2, "spa", "es-ES", track_name="Español"),
        track(
            3,
            "spa",
            "es-419",
            track_name="Español Latino (SDH)",
            flag_hearing_impaired=True,
        ),
        track(4, "eng", "en", track_name="Inglés (Forzados)", forced_track=True),
    )
    for row in rows.values():
        proposal = row["proposal"]
        assert proposal["action"] == "keep"
        assert not any(
            proposal[field] for field in ("name", "language", "language_ietf")
        )


def test_legacy_loss_does_not_authorize_policy_exclusion():
    inv = fixture(track(2, "eng"), track(3, "spa", "es-ES", codec="S_HDMV/PGS"))
    cfg = profile()
    cfg.subtitles.remove_formats = ["pgs"]
    result = compare_policy("/example.mkv", inv, cfg, plan_normalization(inv, cfg))
    row = result["tracks"][1]
    assert row["legacy_changes"] == ["would_drop"] and row["legacy_outputs"] == []
    assert row["proposal"]["action"] == "keep"
    assert policy_counts(result)["legacy_changes"] == {"subtitles_would_drop": 1}


def test_title_only_role_and_contradiction_require_review():
    rows = compare(
        track(2, "eng", track_name="English CC"),
        track(3, "spa", "es-ES"),
        hints={
            "tracks": [
                {"uid": 3, "prediction": "es_LATAM", "contradictions": ["region_tag"]}
            ]
        },
    )
    assert "role_mismatch" in rows[2]["proposal"]["reasons"]
    assert "linguistic_conflict" in rows[3]["proposal"]["reasons"]
    assert all(not row["proposal"]["name"] for row in rows.values())


def test_blocked_never_recommends_changes():
    rows = compare(track(2, "eng"), track(3, "fre", default_track=False), blocked=True)
    assert all(
        row["proposal"]["reasons"] == ("inventory_blocked",)
        and not row["legacy_changes"]
        for row in rows.values()
    )


def test_shadow_explicit_reports_and_cache_invalidation(tmp_path, job, capsys):  # noqa: F811
    root, state, _, args = inputs(tmp_path)
    media = root / "private title.mkv"
    shutil.copyfile(job[2], media)
    before = media.read_bytes()
    initial = run(args, capsys)
    assert "policy_tracks" not in initial["last_known"]["Main"]
    opts = [*args, "--compare-policy"]
    assert shadow.main([*opts, "--limit", "1", "--show-tracks"]) == 0
    detail, summary = map(json.loads, capsys.readouterr().out.splitlines())
    assert detail["file"] == str(media) and detail["comparison"]["tracks"]
    assert summary["last_known"]["Main"]["policy_files"]["compared"] == 1
    assert run(opts, capsys)["progress"]["skipped"] == 1
    assert run(args, capsys)["progress"]["attempted"] == 1
    assert (
        media.read_bytes() == before
        and b"private title" not in (state / shadow.DB).read_bytes()
    )
    with pytest.raises(SystemExit):
        shadow.main([*args, "--show-tracks"])
