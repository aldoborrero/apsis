# nix/packages/pyflows/pyflows/audio.py
"""Audio track selection, filtering, and stereo track creation."""

from dataclasses import dataclass
from typing import Literal

from .config import AudioConfig
from .constants import COMMENTARY_PATTERN, UNTAGGED_LANGUAGES, spanish_variant
from .probe import StreamInfo

# Within Spanish, Castilian first (the default for a Spain household), then an
# untagged dub, then Latin American.
_SPANISH_VARIANT_RANK = {"Spain": 0, None: 1, "Latin America": 2}


def _variant_rank(stream: StreamInfo) -> int:
    if stream.language != "spa":
        return 0
    return _SPANISH_VARIANT_RANK[spanish_variant(stream.title)]


def _main_stream(streams: list[StreamInfo]) -> StreamInfo | None:
    """The source's own audio: flagged original, else default, else first.

    Commentary is only considered when there is nothing else.
    """
    candidates = [s for s in streams if not COMMENTARY_PATTERN.search(s.title)]
    candidates = candidates or streams
    for flagged in ("is_original", "is_default"):
        for stream in candidates:
            if getattr(stream, flagged):
                return stream
    return candidates[0] if candidates else None


AudioActionType = Literal["copy", "encode"]


@dataclass
class AudioAction:
    stream: StreamInfo
    action: AudioActionType
    codec: str = ""
    channels: int = 0
    bitrate: int = 0
    source_index: int = 0  # input stream index for encode source
    original: bool = False  # flag the output track as the original audio


def build_audio_plan(
    streams: list[StreamInfo], config: AudioConfig
) -> list[AudioAction]:
    """Build an ordered list of audio actions from probe data and config.

    Returns a list of AudioAction describing each output audio track:
    copy (passthrough original) or encode (new AAC stereo).
    """
    main = _main_stream(streams)

    # 1. Remove commentary, unless there is nothing else. This runs before the
    # language filter: a commentary in a kept language must not count as a match
    # and push out the film's own audio (an Italian film with an English one).
    kept = list(streams)
    if config.remove_commentary:
        kept = [s for s in streams if not COMMENTARY_PATTERN.search(s.title)] or kept

    # 2. Filter to keep_languages (empty = keep all). The main track and untagged
    # tracks always stay, since either may be the original audio. If no track is in
    # a kept language, keep them all.
    if any(s.language in config.keep_languages for s in kept):
        kept = [
            s
            for s in kept
            if s.language in config.keep_languages
            or s.language in UNTAGGED_LANGUAGES
            or s is main
        ]

    # 3. Sort by priority
    priority_map = {lang: i for i, lang in enumerate(config.priority)}
    kept.sort(
        key=lambda s: (priority_map.get(s.language, 999), _variant_rank(s), s.index)
    )

    # 4. Build actions: for each language group, original then stereo copy
    actions: list[AudioAction] = []
    stereo_languages = set(config.add_stereo.languages)

    stereo_present_by_language = {
        language
        for language in stereo_languages
        if any(
            s.language == language and s.channels <= config.add_stereo.channels
            for s in kept
        )
    }

    for stream in kept:
        keep_original = (
            stream.channels <= 2
            or config.preserve_surround
            # No stereo derivative will stand in for it.
            or stream.language not in stereo_languages
        )
        if keep_original:
            # Flag a main track kept despite its language: the next pass cannot
            # rely on the default flag, which moves to default_language.
            original = stream.is_original or (
                stream is main and stream.language not in config.keep_languages
            )
            actions.append(
                AudioAction(stream=stream, action="copy", original=original)
            )

        # Add stereo if surround and language matches, unless one is already present
        if (
            stream.channels > config.add_stereo.channels
            and stream.language in stereo_languages
            and stream.language not in stereo_present_by_language
        ):
            actions.append(
                AudioAction(
                    stream=stream,
                    action="encode",
                    codec=config.add_stereo.codec,
                    channels=config.add_stereo.channels,
                    bitrate=config.add_stereo.bitrate,
                    source_index=stream.index,
                )
            )
            stereo_present_by_language.add(stream.language)

    return actions
