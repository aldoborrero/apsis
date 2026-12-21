"""Display conventions for the audit. No filtering, probes or write operations."""

import re
from dataclasses import dataclass


@dataclass(frozen=True)
class Language:
    code: str
    ietf: str
    name: str


LANGUAGES = {
    "es-es": Language("spa", "es-ES", "Español"),
    "es-419": Language("spa", "es-419", "Español Latino"),
    "en": Language("eng", "en", "Inglés"),
    "ja": Language("jpn", "ja", "Japonés"),
}
# Do not generalize every Spanish locale to Spain or Latin America.
_LATIN = frozenset(
    [
        "ar",
        "bo",
        "cl",
        "co",
        "cr",
        "cu",
        "do",
        "ec",
        "gt",
        "hn",
        "mx",
        "ni",
        "pa",
        "pe",
        "pr",
        "py",
        "sv",
        "uy",
        "ve",
    ]
)
_CODECS = {
    "aac": "AAC",
    "ac3": "AC-3",
    "eac3": "E-AC-3",
    "truehd": "TrueHD",
    "flac": "FLAC",
    "dts": "DTS",
    "opus": "Opus",
    "vorbis": "Vorbis",
    "mp3": "MP3",
}
_LAYOUTS = {"mono": "1.0", "stereo": "2.0", "5.1(side)": "5.1"}


def region_for(tag: str | None) -> str | None:
    tag = (tag or "").lower()
    if tag in ("es-es", "es-419"):
        return tag
    if tag.startswith("es-") and tag[3:] in _LATIN:
        return "es-419"
    return None


def subtitle_title(name: str, track: dict) -> str:
    """A semantic role comes from flags, not a model score."""
    flags = track["flags"]
    tags = []
    if flags["forced_track"]:
        tags.append("Forzados")
    if re.search(r"\bCC\b", track["name"], re.IGNORECASE):
        tags.append("CC")
    elif flags["flag_hearing_impaired"]:
        tags.append("SDH")
    return name + "".join(f" ({tag})" for tag in tags)


def audio_title(name: str, stream: dict) -> str | None:
    """Never infer Atmos, DTS profiles or an LFE channel from channel count."""
    codec = _CODECS.get(stream.get("codec_name"))
    if not name or not codec:
        return None
    layout = stream.get("channel_layout") or ""
    layout = _LAYOUTS.get(layout, layout)
    if not re.fullmatch(r"\d+\.\d+", layout) or sum(
        map(int, layout.split("."))
    ) != stream.get("channels"):
        return None
    return f"{name} ({codec} {layout})"
