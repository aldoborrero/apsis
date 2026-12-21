"""Synthetic, authenticated cache fixtures. Hooks must never launch inference."""

import json
import logging
import os
import subprocess
from copy import deepcopy
from pathlib import Path

import pytest
from pydantic import ValidationError
from test_normalization import fixture, plugin, profile, track  # noqa: F401

import evaluate_ugiat as ev
from _engine import cache_worker, inventory, ugiat
from _engine.normalization import plan_normalization
from _engine.review import spanish_text_hint
from _engine.ugiat_report import evidence_report


def setup(
    tmp_path,
    *,
    left="Spanish Full",
    right="Full",
    left_region="es-ES",
    region="es-419",
    right_codec="S_TEXT/UTF8",
    flags=None,
    single=False,
    group=None,
):
    path = tmp_path / "fixture.mkv"
    path.write_bytes(b"synthetic")
    cache = tmp_path / "evidence"
    cache.mkdir(mode=0o700)
    key = tmp_path / "key"
    key.write_bytes(os.urandom(32))
    key.chmod(0o400)
    policy = profile(ugiat=dict(cache_dir=str(cache), key_file=str(key)))
    subs = [track(72, "spa", left_region, track_name=left), track(8, "eng")]
    if not single:
        subs.append(
            track(
                44, "spa", region, track_name=right, codec=right_codec, **(flags or {})
            )
        )
    if group == "audio":
        subs.extend(
            track(
                uid,
                "spa",
                kind="audio",
                codec="A_AC3",
                audio_channels=2,
                default_track=uid == 21,
            )
            for uid in (21, 22)
        )
    elif group == "english":
        subs.append(track(23, "eng"))
    elif group == "target":
        subs.append(track(24, "spa", "es-ES", track_name=left))
    src = fixture(*subs)
    src["mkv"]["attachments"] = []
    ff = src["ffprobe"]
    ff["format"]["duration"] = "2100.0"
    ff["format"]["nb_streams"] = len(ff["streams"])
    if group == "english":
        ff["streams"].sort(key=lambda s: s["tags"]["language"] != "eng")
    if group == "audio":
        for stream in ff["streams"][:2]:
            stream["disposition"] = {"default": int(stream["index"] == 221)}
    # Deliberately different mkvmerge ID, UID, global index and 0:s:N order.
    for i, stream in enumerate(ff["streams"]):
        stream["index"] = i
    src = inventory.assemble(src["mkv"], ff, src["headers"])
    src["source_identity"] = ugiat.identity(path.stat())
    return path, src, policy


def warm(case, predictions=None, *, lexical=None):
    path, src, policy = case
    cfg = policy.normalization.ugiat
    spans, bindings = ugiat.bindings(src, path, cfg.window_seconds)
    files = {}
    for index, binding in bindings.items():
        uid = binding[0]
        scores = (predictions or {}).get(
            uid, [0.97, 0.93, 0.91] if uid == 72 else [0.12, 0.07, 0.03]
        )
        windows = [
            dict(
                start_s=start,
                duration_s=duration,
                tokens=50 if p is not None else 0,
                probabilities=None if p is None else dict(es_ES=p, es_LATAM=1 - p),
            )
            for p, (start, duration) in zip(scores, spans, strict=True)
        ]
        result = dict(
            windows=windows, baseline=spanish_text_hint((lexical or {}).get(uid, []))
        )
        target = ugiat.cache_path(
            Path(cfg.cache_dir),
            src["source_identity"],
            index,
            spans,
            cfg.window_seconds,
            binding,
        )
        ev.cache_write(target, result, ugiat.read_secret(cfg.key_file))
        files[uid] = target
    return files


def read(case):
    path, src, policy = case
    plan = plan_normalization(src, policy)
    before = deepcopy((plan, src))
    appendix = evidence_report(path, src, plan, policy.normalization.ugiat)
    assert (plan, src) == before
    return appendix


def test_opt_in_only_in_preview():
    assert profile().normalization.ugiat is None
    args = dict(cache_dir="/var/cache/preview", key_file="/var/secrets/key")
    for invalid in [
        dict(mode="off", ugiat=args),
        dict(ugiat=dict(args, extra=1)),
        dict(ugiat=dict(args, window_seconds=601)),
        dict(ugiat=dict(args, key_file="../key")),
        dict(ugiat=dict(args, cache_dir="/tmp/../other")),
    ]:
        with pytest.raises(ValidationError):
            profile(**invalid)


def test_ranking_only_for_independently_tagged_full_pair(tmp_path):
    case = setup(tmp_path, left="Spanish (Spain) Full", right="Latino Full")
    warm(case)
    result = read(case)
    assert [(t["uid"], t["index"], t["prediction"]) for t in result["tracks"]] == [
        (44, 0, "es_LATAM"),
        (72, 2, "es_ES"),
    ]
    (pair,) = result["pairs"]
    assert pair["uids"] == [72, 44] and pair["higher_uid"] == 72
    assert pair["median_es_ES"] == [0.93, 0.07] and pair["gap"] == pytest.approx(0.86)
    assert pair["reason"] == "review_only"


@pytest.mark.parametrize(
    "change",
    [
        dict(region="es-ES", right="Full"),
        dict(region="es", right="Latin American Full"),
        dict(right="SDH Full"),
        dict(right="Signs"),
        dict(right="Forced"),
        dict(right="Commentary"),
        dict(right="Full", flags={"flag_hearing_impaired": True}),
        dict(right="Full", flags={"forced_track": True}),
        dict(right="Full", flags={"enabled_track": False}),
        dict(right="Full extras"),
        dict(right=""),
    ],
)
def test_no_role_or_regional_inference(tmp_path, change):
    case = setup(tmp_path, **change)
    warm(case)
    (pair,) = read(case)["pairs"]
    assert pair["reason"] != "review_only" and "higher_uid" not in pair


def title_case(tmp_path, **changes):
    options = dict(
        left="European", right="Latin American", left_region=None, region=None
    )
    return setup(tmp_path, **(options | changes))


def test_title_only_weak_windows_are_descriptive_not_strict(tmp_path):
    case = title_case(tmp_path)
    warm(case, {72: [0.55, 0.61, 0.45], 44: [0.48, 0.44, 0.47]})
    result = read(case)
    assert all(t["prediction"] is None for t in result["tracks"])
    assert {t["reason"] for t in result["tracks"]} == {"discordant", "weak"}
    assert result["pairs"] == [
        dict(uids=[72, 44], reason="distinct_regional_tags_required")
    ]
    (comparison,) = result["title_comparisons"]
    assert comparison == dict(
        uids=[72, 44],
        title_hints=["es-es", "es-419"],
        median_es_ES=[0.55, 0.47],
        delta_es_ES=pytest.approx(0.08),
        higher_uid=72,
        concordance="agree",
        individual_vs_title=["abstain", "abstain"],
        both_named_full=False,
        coverage="unverified",
    )


@pytest.mark.parametrize(
    "left_scores,right_scores,expected,winner,individual",
    [
        ([0.5, 0.9, 0.4], [0.3, 0.5, 0.7], "tie", None, ["abstain", "abstain"]),
        ([0.97, 0.94, 0.98], [0.91, 0.92, 0.89], "disagree", 72, ["disagree", "agree"]),
        ([0.90, 0.92, 0.88], [0.94, 0.97, 0.99], "agree", 44, ["disagree", "agree"]),
    ],
)
def test_title_order_ties_and_discrepancies(
    tmp_path, left_scores, right_scores, expected, winner, individual
):
    case = title_case(tmp_path, left="Latin American", right="European Full")
    warm(case, {72: left_scores, 44: right_scores})
    result = read(case)
    (comparison,) = result["title_comparisons"]
    assert comparison["concordance"] == expected and comparison["higher_uid"] == winner
    assert comparison["individual_vs_title"] == individual
    assert not comparison["both_named_full"] and comparison["coverage"] == "unverified"
    assert comparison["delta_es_ES"] == pytest.approx(
        comparison["median_es_ES"][1] - comparison["median_es_ES"][0]
    )
    if winner:
        assert all(t["prediction"] == "es_ES" for t in result["tracks"])
        assert result["tracks"][1]["contradictions"] == ["title_hint"]
    assert "higher_uid" not in result["pairs"][0]


@pytest.mark.parametrize(
    "changes",
    [
        dict(right="Spanish (Spain)"),
        dict(right="Latin American Spain"),
        dict(right="Spanish"),
        dict(right="Latin American SDH"),
        dict(left="European forced"),
        dict(left="European Signs"),
        dict(right="Latin American Commentary"),
        dict(left="European Extras"),
        dict(flags={"flag_hearing_impaired": True}),
        dict(flags={"forced_track": True}),
        dict(flags={"flag_commentary": True}),
        dict(flags={"flag_original": True}),
        dict(flags={"enabled_track": False}),
        dict(right_codec="S_TEXT/ASS"),
        dict(left_region="es-419"),
        dict(region="es-ES"),
        dict(left_region="es-MX"),
    ],
)
def test_incompatible_title_observations_excluded(tmp_path, changes):
    case = title_case(tmp_path, **changes)
    warm(case)
    assert read(case)["title_comparisons"] == []


def test_title_observation_requires_six_authenticated_scores(tmp_path):
    case = title_case(tmp_path)
    warm(case, {44: [None, 0.03, 0.02]})
    report = read(case)
    assert all(t["prediction"] for t in report["tracks"])
    assert not report["title_comparisons"]
    files = warm(case)
    files[44].write_bytes(b"{}")
    assert not read(case)["title_comparisons"]


def test_single_track_no_assignment(tmp_path):
    case = setup(tmp_path, single=True)
    warm(case, {72: [0.9, 0.05, 0.97]})
    report = read(case)
    assert not report["pairs"] and report["tracks"][0]["prediction"] is None
    assert report["tracks"][0]["reason"] == "discordant"


@pytest.mark.parametrize(
    "values,reason",
    [
        ([0.79, 0.9, 0.93], "weak"),
        ([None, None, 0.92], "insufficient"),
        ([0.8, 0.85, None], "agreement"),
        ([0.95, 0.05, 0.86], "discordant"),
        ([0.04, 0.02, 0.08], "agreement"),
    ],
)
def test_abstention_and_contradiction(tmp_path, values, reason):
    case = setup(tmp_path)
    warm(case, {72: values})
    result = read(case)
    item = result["tracks"][1]
    assert item["reason"] == reason
    assert "higher_uid" not in result["pairs"][0]
    if values[0] == 0.04:
        assert (
            item["contradictions"] == ["region_tag"]
            and item["prediction"] == "es_LATAM"
        )


def test_title_and_baseline_contradictions(tmp_path):
    case = setup(tmp_path, left="Latino Full")
    warm(case, lexical={72: ["vos tenés podés"]})
    result = read(case)
    assert result["tracks"][1]["contradictions"] == [
        "metadata_conflict",
        "title_hint",
        "lexical_hint",
    ]
    assert not result["pairs"]


@pytest.mark.parametrize(
    "issue",
    [
        "missing",
        "payload",
        "unsigned",
        "wrong_track",
        "invalid",
        "symlink",
        "key_link",
        "parent_link",
        "key_mode",
        "entry_mode",
        "cache_mode",
        "hardlink",
        "fifo",
        "large",
        "wrong_key",
        "bad_shape",
    ],
)
def test_only_authenticated_private_bounded_data(tmp_path, issue):
    case = setup(tmp_path)
    files = warm(case)
    target = files[72]
    key = tmp_path / "key"
    cfg = case[2].normalization.ugiat
    if issue == "missing":
        target.unlink()
    if issue == "payload":
        payload = json.loads(target.read_bytes())
        payload["windows"][0]["probabilities"] = {"es_ES": 0.01, "es_LATAM": 0.99}
        target.write_bytes(ugiat.encode(payload))
    if issue == "bad_shape":
        payload = json.loads(target.read_bytes())
        del payload["mac"]
        payload["windows"][1]["start_s"] += 1
        target.write_bytes(ugiat.encode(ugiat.authenticated(payload, key.read_bytes())))
    if issue == "unsigned":
        payload = json.loads(target.read_bytes())
        del payload["mac"]
        target.write_text(json.dumps(payload))
    if issue == "wrong_track":
        target.write_bytes(files[44].read_bytes())
    if issue == "invalid":
        target.write_bytes(b"not JSON")
    if issue == "symlink":
        target.unlink()
        target.symlink_to(files[44])
    if issue == "key_link":
        link = tmp_path / "link"
        link.symlink_to(key)
        cfg.key_file = str(link)
    if issue == "parent_link":
        link = tmp_path / "link"
        link.symlink_to(tmp_path)
        cfg.cache_dir = str(link / "evidence")
    if issue == "key_mode":
        key.chmod(0o644)
    if issue == "entry_mode":
        target.chmod(0o640)
    if issue == "cache_mode":
        target.parent.chmod(0o750)
    if issue == "hardlink":
        os.link(target, tmp_path / "alias")
    if issue == "fifo":
        target.unlink()
        os.mkfifo(target, 0o600)
    if issue == "large":
        target.write_bytes(bytes(4097))
    if issue == "wrong_key":
        key.chmod(0o600)
        key.write_bytes(os.urandom(32))
    result = read(case)
    assert result["status"] == "abstain" or result["tracks"][1]["status"] == "abstain"
    assert all("higher_uid" not in p for p in result.get("pairs", []))


@pytest.mark.parametrize(
    "issue",
    [
        "changed",
        "ambiguous",
        "indices",
        "mapping",
        "policy",
        "model",
        "window",
        "alias",
        "late_change",
    ],
)
def test_source_and_mapping_guard(tmp_path, issue, monkeypatch):
    case = setup(tmp_path)
    warm(case)
    path, src, policy = case
    if issue == "changed":
        path.write_bytes(b"changed")
    if issue == "ambiguous":
        src["blockers"].append("unproven_stream_mapping")
    if issue == "indices":
        src["ffprobe"]["streams"].reverse()
    if issue == "mapping":
        src["mapping"][72] = src["mapping"][44]
    if issue == "policy":
        monkeypatch.setattr(ugiat, "POLICY", "other")
    if issue == "model":
        monkeypatch.setattr(ugiat, "MODEL_SHA", "other")
    if issue == "window":
        policy.normalization.ugiat.window_seconds = 60
    if issue == "alias":
        alias = tmp_path / "alias.mkv"
        alias.symlink_to(path)
        case = alias, src, policy
    if issue == "late_change":
        original = ugiat.signed_entry

        def swap(*args):
            path.write_bytes(b"new")
            return original(*args)

        monkeypatch.setattr(ugiat, "signed_entry", swap)
    result = read(case)
    assert result["status"] == "abstain" or all(
        t["reason"] == "missing_or_stale" for t in result["tracks"]
    )


@pytest.mark.parametrize("code", ["und", "zzz", "spa"])
def test_ambiguous_subtitles_must_be_provably_unrelated(tmp_path, code):
    path, src, _ = setup(tmp_path, group="english")
    for t in src["mkv"]["tracks"]:
        if t["properties"]["language"] == "eng":
            t["properties"]["language"] = code
    for s in src["ffprobe"]["streams"][:2]:
        s["tags"]["language"] = code
    with pytest.raises(ugiat.Failure, match="ambiguous_subtitle"):
        ugiat.bindings(src, path, 180)


@pytest.mark.parametrize("group", ["english", "audio"])
def test_isolated_ambiguity_is_read_only(tmp_path, group, monkeypatch):
    case = setup(tmp_path, group=group)
    path, src, policy = case
    before = deepcopy(src)
    files = warm(case)
    result = read(case)
    assert result["mapping_scope"] == "subtitle_only"
    assert result["inventory_blockers"] == ["unproven_stream_mapping"]
    assert [t["index"] for t in result["tracks"]] == (
        [2, 3] if group == "english" else [0, 2]
    )
    assert result["pairs"][0]["reason"] == "review_only"
    assert src == before
    plan = plan_normalization(src, policy)
    assert plan["classification"] == "blocked" and not plan["reasons"]
    assert plan["blockers"] == ["unproven_stream_mapping"]
    # The cache prototype still sees the unresolved container and stops
    # before creating an intermediate or invoking a writer.
    work = tmp_path / "work"
    work.mkdir(mode=0o700)
    request = dict(
        file_in=str(path),
        original_file_path=str(path),
        cache_path=str(work),
        file_out=str(work / "out.mkv"),
        source_identity=cache_worker.identity(path.stat()),
    )
    monkeypatch.setattr(cache_worker, "inventory_file", lambda *a, **k: src)
    monkeypatch.setattr(
        cache_worker, "_run", lambda *a: pytest.fail("unexpected writer")
    )
    with pytest.raises(ValueError, match="unsupported route"):
        cache_worker.run_fixture_task(request, policy)
    assert not list(work.iterdir())
    files[44].write_bytes(files[72].read_bytes())
    assert read(case)["tracks"][0]["reason"] == "wrong_binding"
    assert src == before and ugiat.source_identity(path) == src["source_identity"]


@pytest.mark.parametrize(
    "problem",
    [
        "missing",
        "extra",
        "count",
        "uid",
        "index",
        "headers",
        "inverse",
        "collision",
        "other",
        "flags",
        "group_flags",
        "mapping",
        "missing_group",
        "missing_target",
        "stale",
    ],
)
def test_no_blanket_mapping_exception(tmp_path, problem):
    case = setup(tmp_path, group="audio")
    path, src, _ = case
    warm(case)
    ff = src["ffprobe"]
    streams = ff["streams"]
    if problem == "missing":
        streams.pop()
    if problem == "extra":
        streams.append(dict(streams[-1], index=len(streams)))
    if problem == "count":
        ff["format"]["nb_streams"] -= 1
    if problem == "uid":
        src["mkv"]["tracks"][-1]["properties"]["uid"] = 72
    if problem == "index":
        streams[1]["index"] = 0
    if problem == "headers":
        src["headers"]["tracks"].pop()
    if problem == "inverse":
        # Two subtitle UIDs claim one global stream; another stream is orphaned.
        src["mkv"]["tracks"][3]["properties"]["track_name"] = "Spanish Full"
        src["mapping"][44] = src["mapping"][72]
    if problem == "collision":
        src["mapping"][72] = src["mapping"][44]
    if problem == "other":
        src["blockers"].append("linked_segment")
    if problem == "flags":
        streams[src["mapping"][72]]["disposition"] = {"forced": 1}
    if problem == "group_flags":
        streams[0]["disposition"]["default"] = 1
    if problem == "mapping":
        src["mapping"][72], src["mapping"][44] = src["mapping"][44], src["mapping"][72]
    if problem == "missing_group":
        streams[0]["tags"]["title"] = "unexpected"
        src["mapping"].update({21: 1, 22: 1})
    if problem == "missing_target":
        streams[src["mapping"].pop(72)]["tags"]["title"] = "other"
    if problem == "stale":
        path.write_bytes(b"changed source")
    with pytest.raises(ugiat.Failure):
        ugiat.bindings(src, path, 180)


@pytest.mark.parametrize(
    "state",
    ["hit", "missing", "changed", "disabled", "error", "audio", "english", "target"],
)
def test_both_hooks_read_only(plugin, tmp_path, monkeypatch, caplog, state):  # noqa: F811
    case = setup(tmp_path, group=state)
    path, src, policy = case
    if state in ("hit", "audio", "english"):
        warm(case)
    if state == "changed":
        path.write_bytes(b"changed")
    if state == "missing":
        (tmp_path / "evidence").rmdir()
    if state == "disabled":
        policy = profile()
    plugin._CFG.profiles["preview"] = policy
    caplog.set_level(logging.INFO, logger=plugin.logger.name)
    original = tmp_path / "original.mkv"
    original.write_bytes(b"different")
    out = tmp_path / "out.mp4"
    out.write_bytes(b"untouched")

    def probe(actual, tool):
        assert actual == str(path)
        return src

    def forbidden(*args, **kwargs):
        pytest.fail("unexpected inference, writer or cache access")

    monkeypatch.setattr(inventory, "inventory_file", probe)
    monkeypatch.setattr(subprocess, "Popen", forbidden)
    monkeypatch.setattr(ev, "cache_write", forbidden)
    monkeypatch.setattr(ev, "predict", forbidden)
    if state == "disabled":
        monkeypatch.setattr(ugiat, "private_read", forbidden)
    if state == "error":

        def fail(*a):
            raise RuntimeError("private error")

        monkeypatch.setattr(ugiat, "private_read", fail)

    def snapshot():
        return {
            p: (p.stat().st_mtime_ns, p.read_bytes() if p.is_file() else None)
            for p in tmp_path.rglob("*")
        }

    before = snapshot()
    scan = dict(path=str(path), add_file_to_pending_tasks=True)
    worker = dict(
        original_file_path=str(original),
        file_in=str(path),
        file_out=str(out),
        exec_command=["stale"],
        repeat=True,
    )
    expected = scan.copy()
    assert plugin.on_library_management_file_test(scan) == expected
    expected = dict(worker, exec_command=[], repeat=False)
    assert plugin.on_worker_process(worker) == expected
    assert snapshot() == before
    assert len(caplog.records) == 2 and "private error" not in caplog.text
    for record in caplog.records:
        report = json.loads(record.getMessage().removeprefix("MKV preview: "))
        assert all(report[k] == v for k, v in plan_normalization(src, policy).items())
        if state == "disabled":
            assert "ugiat" not in report
        elif state in ("hit", "audio", "english"):
            assert report["ugiat"]["pairs"][0]["reason"] == "review_only"
            if state != "hit":
                assert report["classification"] == "blocked"
                assert report["blockers"] == ["unproven_stream_mapping"]
                assert report["ugiat"]["mapping_scope"] == "subtitle_only"
                assert report["ugiat"]["inventory_blockers"] == report["blockers"]
        elif state == "target":
            assert report["classification"] == "blocked"
            assert report["ugiat"] == dict(
                status="abstain", reason="ambiguous_subtitle"
            )
        elif state == "missing":
            assert all(
                t["reason"] == "missing_or_stale" for t in report["ugiat"]["tracks"]
            )
        else:
            assert report["ugiat"]["status"] == "abstain"
