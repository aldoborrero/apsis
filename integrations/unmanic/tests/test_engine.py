"""Tests for the plugin's embedded engine (``_engine``).

Run from the repo root: ``uv run pytest integrations/unmanic/tests``.
"""

import json
import os
import sys

import pytest

PLUGIN_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, PLUGIN_DIR)

from _engine.command import build_encode_command  # noqa: E402
from _engine.config import load_config  # noqa: E402
from _engine.plan import plan_from_probe  # noqa: E402
from _engine.probe import parse_probe_output  # noqa: E402

CONFIG = os.path.join(PLUGIN_DIR, "config.example.yaml")


@pytest.fixture(scope="module")
def cfg():
    return load_config(CONFIG)


def _probe(*streams):
    return parse_probe_output(json.dumps({"streams": list(streams)}))


def _stream(index, codec_type, codec, language=None, title=None, default=0, **extra):
    tags = {}
    if language is not None:
        tags["language"] = language
    if title is not None:
        tags["title"] = title
    return {
        "index": index,
        "codec_type": codec_type,
        "codec_name": codec,
        "tags": tags,
        "disposition": {"default": default},
        **extra,
    }


def _cmd(cfg, profile_name, probe, path="/media/in.mkv", use_cpu=False):
    return build_encode_command(
        path,
        "/cache/out.mkv",
        probe,
        cfg.profiles[profile_name],
        vaapi_device="/dev/dri/renderD128",
        use_cpu=use_cpu,
        hardware_config=cfg.hardware,
    ).build()


def _anime_hevc_with_fonts():
    return _probe(
        _stream(0, "video", "hevc"),
        _stream(1, "audio", "aac", "jpn", channels=2, default=1),
        _stream(2, "subtitle", "ass", "eng", default=1),
        _stream(3, "subtitle", "ass", "fra"),
        _stream(4, "attachment", "ttf"),
    )


def test_hevc_copies_video_and_still_cleans_subtitles(cfg):
    probe = _anime_hevc_with_fonts()
    plan = plan_from_probe("/media/in.mkv", probe, cfg.profiles["anime"])

    assert plan.video.action == "copy"
    assert not plan.should_skip
    assert [s.language for s in plan.subtitles] == ["eng"]

    args = _cmd(cfg, "anime", probe)
    assert args[args.index("-c:v:0") + 1] == "copy"
    assert "0:s:1" not in args  # the French track is not mapped


@pytest.mark.parametrize("use_cpu", [False, True])
def test_mkv_output_keeps_attachments(cfg, use_cpu):
    args = _cmd(cfg, "anime", _anime_hevc_with_fonts(), use_cpu=use_cpu)

    maps = [args[i + 1] for i, a in enumerate(args) if a == "-map"]
    assert "0:t?" in maps
    assert args[args.index("-c:t") + 1] == "copy"
    # Attachments must not disturb the per-type indices of the real streams.
    assert maps[:3] == ["0:v:0", "0:a:0", "0:s:0"]


def test_non_mkv_output_does_not_map_attachments(cfg):
    profile = cfg.profiles["anime"].model_copy(deep=True)
    profile.output.container = "mp4"
    args = build_encode_command(
        "/media/in.mkv",
        "/cache/out.mp4",
        _anime_hevc_with_fonts(),
        profile,
        vaapi_device="/dev/dri/renderD128",
        hardware_config=cfg.hardware,
    ).build()

    assert "0:t?" not in args
    assert "-c:t" not in args


@pytest.mark.parametrize("language", [None, "", "und"])
def test_untagged_audio_gets_a_readable_stable_title(cfg, language):
    probe = _probe(
        _stream(0, "video", "hevc"),
        _stream(1, "audio", "aac", language, channels=2, default=1),
    )
    plan = plan_from_probe("/media/in.mkv", probe, cfg.profiles["tv"])

    assert [a.title_after for a in plan.audio] == ["Unknown / AAC / Stereo"]


def test_untagged_audio_is_compliant_after_its_own_remux(cfg):
    # What the remux of an "und" mp4 track looks like once it is mkv: language
    # dropped to "" and the title written by the previous pass.
    probe = _probe(
        _stream(0, "video", "hevc"),
        _stream(1, "audio", "aac", "", "Unknown / AAC / Stereo", channels=2, default=1),
    )
    plan = plan_from_probe("/media/in.mkv", probe, cfg.profiles["tv"])

    assert plan.should_skip, [r.message for r in plan.reasons]


def _disney_dual_spanish(latin_title="Latin American", spain_title="European"):
    # Disney+ rips tag both Spanish dubs "spa" and tell them apart by title only.
    return _probe(
        _stream(0, "video", "hevc"),
        _stream(1, "audio", "eac3", "eng", channels=6, default=1),
        _stream(2, "audio", "aac", "spa", latin_title, channels=2),
        _stream(3, "audio", "aac", "spa", spain_title, channels=2),
        _stream(4, "audio", "aac", "ger", channels=2),
    )


def test_spanish_variants_keep_distinct_titles_castilian_first(cfg):
    plan = plan_from_probe("/media/in.mkv", _disney_dual_spanish(), cfg.profiles["tv"])

    assert [a.title_after for a in plan.audio] == [
        "English / EAC3 / 5.1",
        "English / AAC / Stereo",
        "Spanish (Spain) / AAC / Stereo",
        "Spanish (Latin America) / AAC / Stereo",
    ]


def test_castilian_is_default_when_spanish_leads(cfg):
    profile = cfg.profiles["tv"].model_copy(deep=True)
    profile.audio.default_language = "spa"
    profile.audio.priority = ["spa", "eng"]
    plan = plan_from_probe("/media/in.mkv", _disney_dual_spanish(), profile)

    assert plan.audio[0].title_after == "Spanish (Spain) / AAC / Stereo"
    assert [a.default for a in plan.audio] == [True, False, False, False]


def test_spanish_variant_titles_are_stable_after_remux(cfg):
    first = plan_from_probe("/media/in.mkv", _disney_dual_spanish(), cfg.profiles["tv"])
    # The remuxed file: tracks in planned order, carrying the titles just written.
    streams = [_stream(0, "video", "hevc")]
    for i, a in enumerate(first.audio, start=1):
        streams.append(
            _stream(i, "audio", a.target_codec, a.language, a.title_after,
                    channels=a.target_channels, default=int(a.default))
        )
    again = plan_from_probe("/media/in.mkv", _probe(*streams), cfg.profiles["tv"])

    assert again.should_skip, [r.message for r in again.reasons]


@pytest.mark.parametrize(
    "title,expected",
    [
        ("European", "Spain"),
        ("Castellano", "Spain"),
        ("Español (España)", "Spain"),
        ("Latin American", "Latin America"),
        ("Latino", "Latin America"),
        ("es-419", "Latin America"),
        ("", None),
        ("Spanish", None),
    ],
)
def test_spanish_variant_detection(title, expected):
    from _engine.constants import spanish_variant

    assert spanish_variant(title) == expected


# --- Audio selection: never lose the film's own audio ---------------------------

COMMENTARY = "Commentary by writer/director Giuseppe Tornatore"


def _audio(index, language, channels=6, title=None, default=0, original=0):
    stream = _stream(
        index, "audio", "ac3", language, title, default=default, channels=channels
    )
    stream["disposition"]["original"] = original
    return stream


def _plan_audio(cfg, *audio, profile="movie"):
    return plan_from_probe(
        "/media/in.mkv", _probe(_stream(0, "video", "hevc"), *audio), cfg.profiles[profile]
    )


def _languages(plan):
    return [a.language for a in plan.audio]


def _remuxed(plan):
    """The streams of the file a plan produces, as the next scan would probe them."""
    return [
        _audio(i, a.language, a.target_channels, a.title_after, int(a.default), int(a.original))
        | {"codec_name": a.target_codec}
        for i, a in enumerate(plan.audio, start=1)
    ]


def test_commentary_never_replaces_a_foreign_main_track(cfg):
    # Cinema Paradiso: the only "kept language" track is the commentary.
    plan = _plan_audio(cfg, _audio(1, "ita", default=1), _audio(2, "eng", 2, COMMENTARY))

    assert _languages(plan) == ["ita"]


@pytest.mark.parametrize("language", [None, "", "und"])
def test_commentary_never_replaces_an_untagged_main_track(cfg, language):
    plan = _plan_audio(
        cfg, _audio(1, language, default=1), _audio(2, "eng", 2, "Director's Commentary")
    )

    assert [a.source_index for a in plan.audio] == [1]


def test_foreign_main_track_survives_next_to_a_dub(cfg):
    plan = _plan_audio(cfg, _audio(1, "ita", 2, default=1), _audio(2, "eng", 2))

    assert sorted(_languages(plan)) == ["eng", "ita"]


def test_untagged_track_survives_next_to_a_tagged_one(cfg):
    plan = _plan_audio(cfg, _audio(1, "eng", 2, default=1), _audio(2, "und", 2))

    assert sorted(_languages(plan)) == ["eng", "und"]


def test_original_flag_beats_the_default_flag(cfg):
    # A French MULTi rip of an American film: French is default, English original.
    plan = _plan_audio(
        cfg, _audio(1, "fre", 2, default=1), _audio(2, "eng", 2, original=1)
    )

    assert _languages(plan) == ["eng"]


def test_other_dubs_are_still_dropped(cfg):
    plan = _plan_audio(
        cfg,
        _audio(1, "eng", 2, default=1),
        _audio(2, "spa", 2),
        _audio(3, "ger", 2),
        _audio(4, "eng", 2, "Commentary"),
    )

    assert _languages(plan) == ["eng", "spa"]


def test_foreign_main_track_survives_a_second_pass(cfg):
    # The first pass makes the English dub the default, so "default" alone would
    # no longer identify the Italian track.
    first = _plan_audio(cfg, _audio(1, "ita", 2, default=1), _audio(2, "eng", 2))
    again = _plan_audio(cfg, *_remuxed(first))

    assert sorted(_languages(again)) == ["eng", "ita"]
    assert again.should_skip, [r.message for r in again.reasons]


def test_original_disposition_reaches_ffmpeg(cfg):
    probe = _probe(
        _stream(0, "video", "hevc"), _audio(1, "ita", 2, default=1), _audio(2, "eng", 2)
    )
    args = _cmd(cfg, "movie", probe)

    assert args[args.index("-disposition:a:0") + 1] == "default"  # English
    assert args[args.index("-disposition:a:1") + 1] == "original"  # Italian


def test_surround_without_a_stereo_derivative_is_kept(cfg):
    profile = cfg.profiles["movie"].model_copy(deep=True)
    profile.audio.preserve_surround = False
    probe = _probe(_stream(0, "video", "hevc"), _audio(1, "fre", default=1))

    assert _languages(plan_from_probe("/media/in.mkv", probe, profile)) == ["fre"]


def test_a_plan_that_would_lose_all_audio_is_refused(cfg, monkeypatch):
    monkeypatch.setattr("_engine.plan.build_audio_plan", lambda streams, config: [])
    plan = _plan_audio(cfg, _audio(1, "eng", default=1))

    assert plan.status == "unsupported"
    assert plan.should_skip
    assert [r.code for r in plan.reasons] == ["audio_would_be_lost"]


def test_a_source_without_audio_is_still_processed(cfg):
    probe = _probe(_stream(0, "video", "h264"))
    plan = plan_from_probe("/media/in.mkv", probe, cfg.profiles["movie"])

    assert plan.status == "changes_required"
