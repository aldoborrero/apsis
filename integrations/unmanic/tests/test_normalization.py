"""CPU-only dry-run tests. No host installation, writer or media library."""

import importlib
import json
import logging
import subprocess
import sys
from copy import deepcopy
from io import BytesIO
from pathlib import Path
from types import SimpleNamespace

import pytest
from pydantic import ValidationError

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from _engine import inventory, normalization  # noqa: E402
from _engine.config import ProfileConfig, PyflowsConfig, load_config  # noqa: E402
from _engine.normalization import plan_normalization  # noqa: E402


def profile(content="movie", **overrides):
    options = dict(mode="dry_run", content_class=content, policy_version="v1")
    options.update(overrides)
    return ProfileConfig(
        video=dict(codec="hevc", skip_codecs=["hevc"]),
        audio={},
        subtitles={},
        output={},
        normalization=options,
    )


@pytest.mark.parametrize(
    "bad",
    [
        dict(mode="apply"),
        dict(mode=True),
        dict(mode="dry-run"),
        dict(content_class="documentary"),
        dict(content_class=None),
        dict(policy_version=1),
        dict(policy_version=None),
        dict(unknown=1),
    ],
)
def test_strict(bad):
    with pytest.raises(ValidationError):
        profile(**bad)


def test_documented_yaml_modes(tmp_path):
    example = Path(__file__).resolve().parents[1] / "config.example.yaml"
    assert all(
        p.normalization.mode == "off" for p in load_config(example).profiles.values()
    )
    config = tmp_path / "config.yaml"
    preview = example.read_text().replace("    # normalization:", "    normalization:")
    config.write_text(preview)
    profiles = load_config(config).profiles
    for name in ("tv", "movie", "anime"):
        assert profiles[name].normalization == profile(name).normalization
    assert profiles["documentary"].normalization.mode == "off"
    config.write_text(preview.replace("mode: dry_run", 'mode: "off"'))
    assert all(
        p.normalization.mode == "off" for p in load_config(config).profiles.values()
    )
    for bad in ("off", "apply"):
        config.write_text(preview.replace("mode: dry_run", f"mode: {bad}"))
        with pytest.raises(ValidationError):
            load_config(config)


def test_default_off_and_container():
    legacy = profile().model_dump(exclude={"normalization"})
    assert ProfileConfig(**legacy).normalization.mode == "off"
    with pytest.raises(ValidationError):
        ProfileConfig(**dict(profile().model_dump(), output={"container": "mp4"}))


def track(
    uid, language="und", ietf=None, kind="subtitles", codec="S_TEXT/UTF8", **fields
):
    p = dict(uid=uid, language=language, codec_id=codec, **fields)
    if ietf:
        p["language_ietf"] = ietf
    return {"id": uid + 100, "type": kind, "properties": p}


def fixture(*tracks, codec="hevc", **video):
    first = track(
        1,
        kind="video",
        codec="V_MPEGH/ISO/HEVC" if codec == "hevc" else "V_MPEG4/ISO/AVC",
    )
    mkv = dict(
        container=dict(
            type="Matroska",
            recognized=True,
            supported=True,
            properties=dict(segment_uid="abc", title="Original"),
        ),
        tracks=[first, *tracks],
        attachments=[{"file_name": "font.ttf"}],
        global_tags=[{"num_entries": 1}],
        track_tags=[],
        chapters=[{"num_entries": 1}],
    )
    streams = []
    for t in mkv["tracks"]:
        p = t["properties"]
        s = dict(
            index=p["uid"] + 200,
            codec_type=t["type"].removesuffix("s"),
            codec_name=inventory._CODECS[p["codec_id"]],
            tags={"language": p["language"], "title": p.get("track_name", "")},
        )
        if "audio_channels" in p:
            s["channels"] = p["audio_channels"]
        streams.insert(0, s)
    streams[-1].update(video)
    return inventory.assemble(
        mkv,
        {"format": {"format_name": "matroska,webm"}, "streams": streams},
        dict(
            links=[],
            unknown=[],
            tags=["tag"],
            chapters=["edition"],
            tracks=[
                dict(
                    uid=t["properties"]["uid"],
                    language=True,
                    language_ietf="language_ietf" in t["properties"],
                )
                for t in mkv["tracks"]
            ],
        ),
    )


@pytest.mark.parametrize(
    "content,order",
    [
        ("movie", [1, 5, 3, 6, 4, 2, 7, 8]),
        ("tv", [1, 5, 3, 6, 4, 2, 7, 8]),
        ("anime", [1, 5, 3, 6, 4, 7, 2, 8]),
    ],
)
def test_golden_order_and_preservation(content, order):
    source = fixture(
        track(2, "fre"),
        track(
            3,
            "jpn",
            kind="audio",
            codec="A_DTS",
            audio_channels=8,
            flag_original=True,
            flag_commentary=True,
            track_name="Commentary",
        ),
        track(4, "eng", codec="S_HDMV/PGS", flag_hearing_impaired=True),
        track(5, "spa", "es-ES", codec="S_TEXT/ASS", forced_track=True),
        track(6, "spa", "es-419", track_name="Latino"),
        track(7, "jpn", flag_visual_impaired=True),
        track(8, "und", enabled_track=False),
    )
    original = deepcopy(source)
    plan = plan_normalization(source, profile(content))
    assert plan_normalization(source, profile(content)) == plan
    assert source == original
    assert plan["classification"] == "remux"
    assert plan["operations"] == [
        dict(code="subtitle_order", before=list(range(1, 9)), after=order)
    ]
    assert [t["uid"] for t in plan["desired"]["tracks"]] == order
    assert all(t["before"] == t["after"] for t in plan["tracks"])
    assert plan["tracks"][2]["after"]["flags"]["flag_original"]
    assert plan["tracks"][3]["after"]["flags"]["flag_hearing_impaired"]
    assert plan["tracks"][4]["after"]["flags"]["forced_track"]
    assert not plan["tracks"][-1]["after"]["flags"]["enabled_track"]
    assert ("japanese_exclusion_review:7" in plan["warnings"]) == (content != "anime")
    assert plan["alternatives"][-1] == dict(
        uid=6, reason="regional_fallback", possible_pairs=[]
    )


@pytest.mark.parametrize(
    "legacy,ietf,name,expected",
    [
        ("spa", None, "Castellano", "es"),
        ("spa", "es", "Latino", "es"),
        ("und", None, "Generated", "und"),
        ("jpn", "es-ES", "", "conflict"),
        ("spa", "es-419", "Castellano", "conflict"),
        ("spa", "es-ES", "Latino", "conflict"),
        ("eng", "ja", "", "conflict"),
        ("jpn", None, "English", "conflict"),
    ],
)
def test_no_inferred_region_or_exclusion(legacy, ietf, name, expected):
    result = plan_normalization(
        fixture(track(2, legacy, ietf, track_name=name)), profile()
    )
    assert result["classification"] == "noop"
    assert result["tracks"][1]["evidence"]["language"] == expected
    assert not result["alternatives"]
    assert not result["operations"]


@pytest.mark.parametrize(
    "role",
    [
        {},
        dict(flag_hearing_impaired=True),
        dict(flag_commentary=True),
        dict(forced_track=True),
        dict(track_name="Signs"),
        dict(track_name="Songs"),
    ],
)
def test_coverage_never_implied(role):
    source = fixture(
        track(2, "spa", "es-ES", track_name="España"), track(3, "spa", "es-419", **role)
    )
    plan = plan_normalization(source, profile())
    assert not plan["operations"] and not plan["blockers"]
    assert plan["alternatives"][0]["possible_pairs"] == ([] if role else [2])
    assert len(plan["desired"]["tracks"]) == 3


def test_latin_only_and_stable_ties():
    plan = plan_normalization(
        fixture(
            track(2, "eng"),
            track(3, "spa", "es-419"),
            track(4, "eng", track_name="SDH"),
        ),
        profile(),
    )
    assert plan["operations"][0]["after"] == [1, 3, 2, 4]
    assert plan["alternatives"][0]["reason"] == "regional_fallback"


def test_last_japanese_and_defaults():
    source = fixture(track(2, "jpn"))
    plan = plan_normalization(source, profile())
    assert (
        plan["alternatives"][0]["last"]
        and plan["alternatives"][0]["flags"]["default_track"]
    )
    assert plan == plan_normalization(
        fixture(track(2, "jpn", default_track=True, forced_track=False)), profile()
    )
    assert not plan_normalization(
        fixture(track(2, "jpn", default_track=False)), profile()
    )["desired"]["tracks"][1]["flags"]["default_track"]


def test_verified_metadata_only_and_no_guesses():
    source = fixture(track(2, "spa"), track(3, "und", track_name="Extended edition"))
    trusted = dict(
        segment_uid="abc",
        exact_edition=True,
        title="Episode 1",
        tracks={
            2: dict(name="Spanish", language="spa", language_ietf="es-ES"),
            3: dict(name="English"),
        },
    )
    for untrusted in (
        None,
        dict(trusted, segment_uid="wrong"),
        dict(trusted, exact_edition=False),
    ):
        assert (
            plan_normalization(source, profile(), untrusted)["classification"] == "noop"
        )
    result = plan_normalization(source, profile(), trusted)
    assert result["classification"] == "metadata"
    assert result["desired"]["title"] == "Episode 1"
    assert result["desired"]["tracks"][1]["language_ietf"] == "es-ES"
    assert result["desired"]["tracks"][2]["name"] == "Extended edition"
    assert result["reasons"] == ["segment_title", "verified_track_metadata"]
    assert source["mkv"]["container"]["properties"]["title"] == "Original"


@pytest.mark.parametrize(
    "video",
    [
        dict(color_transfer="smpte2084"),
        dict(color_transfer="arib-std-b67"),
        dict(side_data_list=[{"side_data_type": "DOVI configuration record"}]),
    ],
)
def test_copy_warning_is_not_work(video):
    plan = plan_normalization(fixture(codec="h264", **video), profile())
    assert (plan["classification"], plan["warnings"], plan["operations"]) == (
        "noop",
        ["hdr_copy"],
        [],
    )


def test_conflicting_verified_facts_do_not_overwrite():
    source = fixture(track(2, "spa", "es-419"))
    trusted = dict(
        segment_uid="abc",
        exact_edition=True,
        tracks={2: dict(name="Spain", language="spa", language_ietf="es-ES")},
    )
    plan = plan_normalization(source, profile(), trusted)
    assert "conflicting_track_facts:2" in plan["warnings"]
    assert plan["tracks"][1]["before"] == plan["tracks"][1]["after"]
    assert not plan["operations"]


def test_protected_unknowns_and_missing_evidence():
    source = fixture(track(2, "eng"))
    source["mkv"]["tracks"][1]["type"] = "buttons"
    source["headers"]["tags"] = []
    source["headers"]["tracks"].reverse()
    result = plan_normalization(
        inventory.assemble(source["mkv"], source["ffprobe"], source["headers"]),
        profile(),
    )
    assert result["classification"] == "blocked"
    assert set(result["blockers"]) == {
        "track_identity_disagreement",
        "missing_tags",
        "unproven_stream_mapping",
        "unknown_track:2",
    }
    assert not result["reasons"]
    assert len(result["desired"]["tracks"]) == 2


def test_missing_language_is_not_generated_english():
    source = fixture(track(2, "und"), track(3, "eng"))
    source["headers"]["tracks"][2]["language"] = False
    plan = plan_normalization(source, profile())
    assert plan["classification"] == "noop"
    assert plan["tracks"][2]["evidence"]["missing_language"]
    assert not plan["tracks"][2]["after"]["language"]


def test_mapping_and_encode_safety():
    source = fixture(track(2, "spa"), track(3, "spa"))
    assert plan_normalization(source, profile())["blockers"] == [
        "unproven_stream_mapping"
    ]
    source = fixture(codec="h264")
    assert source["mapping"] == {1: 201}
    encode = plan_normalization(source, profile())
    assert encode["classification"] == "existing_encode"
    assert encode["desired"]["tracks"][0]["codec"] == "V_MPEGH/ISO/HEVC"
    assert (
        plan_normalization(fixture(codec="h264", closed_captions=1), profile())[
            "classification"
        ]
        == "blocked"
    )
    source["headers"]["links"].append("other")
    assert inventory.assemble(source["mkv"], source["ffprobe"], source["headers"])[
        "blockers"
    ] == ["linked_segment"]


def test_disposition_disagreement_blocks_even_a_valid_mapping():
    source = fixture(track(2, "eng", forced_track=True))
    source["ffprobe"]["streams"][0]["disposition"] = {"forced": 0}
    result = inventory.assemble(source["mkv"], source["ffprobe"], source["headers"])
    plan = plan_normalization(result, profile())
    assert plan["classification"] == "blocked"
    assert plan["blockers"] == ["flag_disagreement:2"]
    assert not plan["reasons"]


def test_multiple_videos_and_audio_variants():
    source = fixture(
        track(2, "eng", kind="video", codec="V_VP9"),
        track(3, "spa", kind="audio", codec="A_AC3", audio_channels=6),
        track(4, "spa", kind="audio", codec="A_AC3", audio_channels=2),
        codec="h264",
    )
    plan = plan_normalization(source, profile())
    assert plan["blockers"] == ["unsafe_video_encode"]
    assert not plan["operations"]
    assert all(t["before"] == t["after"] for t in plan["tracks"])


def test_idempotent_after_muxer_id_changes_and_aliases():
    source = fixture(
        track(2, "eng"),
        track(3, "spa", "es-ES"),
        track(4, "eng", "en", track_name="SDH"),
    )
    plan = plan_normalization(source, profile())
    assert plan["operations"][0]["after"] == [1, 3, 2, 4]
    for key in ("mkv", "headers"):
        tracks = source[key]["tracks"]
        tracks[1], tracks[2] = tracks[2], tracks[1]
    for index, track_info in enumerate(source["mkv"]["tracks"]):
        track_info["id"] = index
    repeat = plan_normalization(
        inventory.assemble(source["mkv"], source["ffprobe"], source["headers"]),
        profile(),
    )
    assert repeat["desired"] == plan["desired"]
    assert repeat["classification"] == "noop" and not repeat["reasons"]


def element(key, data):
    assert len(data) < 127
    return bytes.fromhex(key) + bytes([128 + len(data)]) + data


def sample():
    return element("1a45dfa3", element("4282", b"matroska")) + element(
        "18538067",
        element("1549a966", element("7ba9", b"Original"))
        + element("1654ae6b", element("ae", element("73c5", b"\x01")))
        + element("1f43b675", b"ignored")
        + element("1043a770", element("45b9", element("b6", element("91", b"\x00"))))
        + element(
            "1254c367", element("7373", element("67c8", element("4487", b"tag")))
        ),
    )


@pytest.mark.parametrize("count", [1, 928, 4096])
def test_preview_zero_tail(count):
    headers = inventory.read_headers(BytesIO(sample() + bytes(count)))
    assert headers == dict(
        inventory.read_headers(BytesIO(sample())), trailing_zero_bytes=count
    )
    source = fixture()
    plan = plan_normalization(
        inventory.assemble(source["mkv"], source["ffprobe"], headers), profile()
    )
    assert plan["classification"] == "noop" and not plan["operations"]
    assert plan["warnings"] == ["trailing_zero_padding"]
    assert plan["trailing_zero_bytes"] == count


@pytest.mark.parametrize(
    "tail", [bytes(927) + b"X", bytes(4097), element("18538067", b"") + bytes(8)]
)
def test_invalid_segment_tail(tail):
    with pytest.raises(ValueError):
        inventory.read_headers(BytesIO(sample() + tail))


def test_zero_tail_does_not_mask_invalid_segment():
    raw = sample()
    size_pos = raw.index(bytes.fromhex("18538067")) + 4
    for malformed in (
        raw[:-1],  # explicit Segment extends past EOF
        raw[:size_pos] + b"\xff" + raw[size_pos + 1 :] + bytes(928),  # unknown size
        raw[:size_pos]
        + bytes([raw[size_pos] + 1])
        + raw[size_pos + 1 :]
        + bytes(928),  # zero inside Segment
    ):
        with pytest.raises(ValueError):
            inventory.read_headers(BytesIO(malformed))


def test_read_only_probe(tmp_path, monkeypatch):
    path = tmp_path / "one.mkv"
    path.write_bytes(sample())
    source = fixture()
    commands = []

    def run(argv, **kwargs):
        commands.append(argv)
        assert kwargs["check"] and kwargs["timeout"] == 120
        data = source["mkv" if argv[0] == "mkvmerge" else "ffprobe"]
        return SimpleNamespace(stdout=json.dumps(data), stderr=b"")

    monkeypatch.setattr(subprocess, "run", run)
    result = inventory.inventory_file(path, "ffprobe")
    assert not result["blockers"]
    assert result["headers"]["tracks"] == [
        dict(uid=1, language=False, language_ietf=False)
    ]
    assert result["headers"]["chapters"] == [[(0x45B9, [(0xB6, [(0x91, "00")])])]]
    assert "746167" in repr(result["headers"]["tags"])
    assert commands[0] == ["mkvmerge", "-J", str(path)]
    assert commands[1][0] == "ffprobe" and "-show_chapters" in commands[1]
    assert path.read_bytes() == sample()
    with pytest.raises(inventory.OutOfScope):
        inventory.read_headers(BytesIO(element("1a45dfa3", element("4282", b"webm"))))
    with pytest.raises(ValueError):
        inventory.read_headers(BytesIO(sample()[:-1]))


@pytest.fixture
def plugin(monkeypatch, tmp_path):
    monkeypatch.setitem(
        sys.modules,
        "unmanic.libs.unplugins.settings",
        SimpleNamespace(PluginSettings=object),
    )
    mod = importlib.import_module("plugin")
    cfg = PyflowsConfig(
        profiles={"outer": profile(mode="off"), "preview": profile()},
        libraries=[
            dict(name="outer", path=str(tmp_path.parent), profile="outer"),
            dict(name="inner", path=str(tmp_path), profile="preview"),
        ],
    )
    monkeypatch.setattr(mod, "_CFG", cfg)
    for name in (
        "plan_file",
        "probe_file",
        "build_encode_command",
        "_extract_closed_captions",
    ):
        monkeypatch.setattr(
            mod, name, lambda *a, **kw: pytest.fail("legacy/writer call")
        )
    monkeypatch.setattr(
        subprocess, "run", lambda *a, **kw: pytest.fail("unexpected tool call")
    )
    return mod


@pytest.mark.parametrize("queue", [True, False, None])
@pytest.mark.parametrize(
    "scenario,classification",
    [
        ("encode", "existing_encode"),
        ("gone", "blocked"),
        ("missing_tool", "blocked"),
        ("other.mp4", "out_of_scope"),
        ("fake", "out_of_scope"),
        ("warning", "blocked"),
        ("planner_error", "blocked"),
        ("bad_json", "blocked"),
        ("timeout", "blocked"),
        ("noop", "noop"),
    ],
)
def test_both_hooks(
    plugin, tmp_path, monkeypatch, caplog, scenario, classification, queue
):
    caplog.set_level(logging.INFO, logger=plugin.logger.name)
    src = tmp_path / ("other.mp4" if scenario.endswith("mp4") else "sample.MKV")
    if scenario != "gone":
        src.write_bytes(sample() if scenario != "fake" else b"not mkv")
    (tmp_path / "sample.srt").write_bytes(b"external")
    out = tmp_path / "cache.mp4"
    out.write_bytes(b"unchanged")

    def snapshot():
        return {
            p.name: (p.stat().st_mtime_ns, p.read_bytes()) for p in tmp_path.iterdir()
        }

    before = snapshot()
    if scenario == "encode":
        monkeypatch.setattr(
            inventory, "inventory_file", lambda *a: fixture(codec="h264")
        )
    elif scenario in ("planner_error", "noop"):
        monkeypatch.setattr(inventory, "inventory_file", lambda *a: fixture())
        if scenario == "planner_error":

            def broken(*args):
                raise RuntimeError("injected")

            monkeypatch.setattr(normalization, "plan_normalization", broken)
    elif scenario in ("missing_tool", "warning", "bad_json", "timeout"):

        def fail(argv, **kwargs):
            assert argv[0] == "mkvmerge"
            if scenario == "bad_json":
                return SimpleNamespace(stdout=b"{", stderr=b"")
            if scenario == "timeout":
                raise subprocess.TimeoutExpired(argv, 120)
            if scenario == "warning":
                raise subprocess.CalledProcessError(1, argv)
            raise FileNotFoundError("mkvmerge")

        monkeypatch.setattr(subprocess, "run", fail)
    scan = dict(path=str(src))
    if queue is not None:
        scan["add_file_to_pending_tasks"] = queue
    expected = scan.copy()
    assert plugin.on_library_management_file_test(scan) == expected
    worker = dict(
        original_file_path=str(src),
        file_in=str(src),
        file_out=str(out),
        exec_command=["stale"],
        repeat=True,
    )
    expected = dict(worker, exec_command=[], repeat=False)
    assert plugin.on_worker_process(worker) == expected
    reports = [
        json.loads(r.getMessage().removeprefix("MKV preview: ")) for r in caplog.records
    ]
    assert [r["stage"] for r in reports] == ["scan", "worker"]
    assert all(
        r["classification"] == classification and r["profile"] == "preview"
        for r in reports
    )
    assert reports[0]["config_digest"] == reports[1]["config_digest"]
    assert snapshot() == before


def test_no_legacy_bypass_on_path_variants(plugin, tmp_path):
    src = tmp_path / "sample.mkv"
    src.write_bytes(b"not matroska")
    alias = f"{tmp_path.parent}/./{tmp_path.name}/sample.mkv"
    assert plugin.on_library_management_file_test({"path": alias}) == {"path": alias}
    outer = str(tmp_path.parent / "outside.mkv")
    for original, file_in in ((outer, str(src)), (alias, str(src)), (str(src), outer)):
        request = dict(
            original_file_path=original, file_in=file_in, exec_command=["stale"]
        )
        assert plugin.on_worker_process(request) == dict(
            original_file_path=original, file_in=file_in, exec_command=[], repeat=False
        )


def test_excluded_and_off(plugin, tmp_path, monkeypatch):
    sidecar = str(tmp_path / "anything.srt")
    assert plugin.on_library_management_file_test({"path": sidecar}) == {
        "path": sidecar
    }
    legacy = str(tmp_path.parent / (tmp_path.name + "-other") / "outside.mkv")
    monkeypatch.setattr(
        plugin,
        "plan_file",
        lambda *a, **kw: SimpleNamespace(should_skip=False, reasons=[]),
    )
    assert plugin.on_library_management_file_test({"path": legacy})[
        "add_file_to_pending_tasks"
    ]
