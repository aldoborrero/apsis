"""Pure, advisory cleanup rules. No output is an executable normalization plan."""

import re
from collections import Counter
from dataclasses import dataclass, replace
from typing import Literal

from .track_labels import LANGUAGES, audio_title, region_for, subtitle_title

# Explicit exclusions only. Unknown, mixed, unrecognized and private codes survive.
_OTHER = frozenset(
    [
        "pt",
        "fr",
        "zh",
        "de",
        "it",
        "cs",
        "da",
        "el",
        "fi",
        "hu",
        "ko",
        "nl",
        "no",
        "pl",
        "ro",
        "sv",
        "tr",
    ]
)
_PROTECTED = (
    "flag_visual_impaired",
    "flag_text_descriptions",
    "flag_commentary",
    "flag_original",
)
_SPECIAL = re.compile(
    r"\b(commentary|comentarios?|director|description|audiodescripción|signs|songs|"
    r"carteles|canciones|karaoke|lyrics|dubtitles|atmos|dts[- ]?hd)\b",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class Rules:
    retain: frozenset[str]
    exclude: frozenset[str]


_GENERAL = Rules(frozenset({"es-es", "es-419", "en"}), _OTHER | {"ja"})
PROFILES = {
    "movie": _GENERAL,
    "tv": _GENERAL,
    "anime": Rules(_GENERAL.retain | {"ja"}, _OTHER),
}


@dataclass(frozen=True)
class Decision:
    uid: int
    action: Literal["keep", "review", "propose_removal"]
    reasons: tuple[str, ...]
    # Differences only. A review may include a tentative spelling, never a command.
    name: str | None = None
    language: str | None = None
    language_ietf: str | None = None


def _special(track):
    flags = track["flags"]
    return (
        not flags["enabled_track"]
        or any(flags[f] for f in _PROTECTED)
        or bool(_SPECIAL.search(track["name"]))
    )


def _retained_subtitle(item, rules):
    track, evidence = item["before"], item["evidence"]
    return (
        track["type"] == "subtitles"
        and evidence["language"] in rules.retain
        and not _special(track)
        and not track["flags"]["forced_track"]
        and not evidence["role_differences"]
    )


def _exclusion(track, evidence, has_anchor) -> Decision:
    uid, flags = track["uid"], track["flags"]
    if not has_anchor:
        return Decision(uid, "review", ("no_retained_subtitle",))
    if (
        flags["default_track"]
        or flags["forced_track"]
        or flags["flag_hearing_impaired"]
    ):
        return Decision(uid, "review", ("protected_flags",))
    if track["codec"] != "S_TEXT/UTF8":
        return Decision(uid, "review", ("protected_format",))
    if evidence["role_differences"] or set(evidence["roles"]) - {"unspecified", "full"}:
        return Decision(uid, "review", ("uncertain_role",))
    return Decision(uid, "propose_removal", ("outside_language_policy",))


def _resolve_language(track, evidence):
    lang = evidence["language"]
    if lang != "es":
        return lang, ()
    tag, hints = track["language_ietf"], evidence["region_hints"]
    region = region_for(tag)
    if region:
        if hints and hints != [region]:
            return None, ("region_conflict",)
        return region, ()
    if len(hints) == 1 and (tag or "es").lower() == "es":
        return hints[0], ("title_region_only",)
    return None, ("region_unverified",)


def _metadata(track, evidence, stream, hint) -> Decision:
    uid, flags = track["uid"], track["flags"]
    audio = track["type"] == "audio"
    lang, review = _resolve_language(track, evidence)
    if not lang:
        return Decision(uid, "review", review)
    if lang not in LANGUAGES:
        if audio:
            return Decision(uid, "keep", ("preserve_audio",))
        return Decision(uid, "review", ("unclassified_language",))
    if hint and hint.get("contradictions"):
        return Decision(uid, "review", ("linguistic_conflict",))
    if evidence["role_differences"]:
        review += ("role_mismatch",)
    if any(d.endswith(":title_only") for d in evidence["role_differences"]):
        return Decision(uid, "review", review)
    label = LANGUAGES[lang]
    if audio:
        name = audio_title(label.name, stream)
        if not name or flags["flag_hearing_impaired"] or flags["forced_track"]:
            return Decision(uid, "review", ("audio_details_unverified",))
    else:
        name = subtitle_title(label.name, track)
    if track["name"] == name:
        name = None
    elif track["name"]:
        # Unstructured names may carry edition, accessibility or fansub information.
        review += ("existing_title",)
    tag = track["language_ietf"]
    # Preserve more specific tags, e.g. es-MX and en-GB.
    retag = not tag or (tag.lower() == "es" and lang.startswith("es-"))
    fallback = not audio and lang == "es-419"
    return Decision(
        uid,
        "review" if review else "keep",
        review + (("regional_fallback",) if fallback else ()),
        name=name,
        language=label.code if track["language"] != label.code else None,
        language_ietf=label.ietf if retag else None,
    )


def _decide(item, rules, stream, has_anchor, hint):
    track, evidence = item["before"], item["evidence"]
    lang = evidence["language"]
    if lang in ("und", "conflict", "mul", "mis", "zxx") or evidence["missing_language"]:
        return Decision(track["uid"], "review", ("uncertain_language",))
    if _special(track):
        return Decision(track["uid"], "review", ("preserve_special_track",))
    if track["type"] == "subtitles" and lang in rules.exclude:
        return _exclusion(track, evidence, has_anchor)
    return _metadata(track, evidence, stream, hint)


def _avoid_collisions(items, decisions):
    # Include existing titles even if another proposal might rename them later.
    counts = Counter()
    for item, decision in zip(items, decisions, strict=True):
        track = item["before"]
        for name in (track["name"], decision.name):
            if name:
                counts[track["type"], name.casefold()] += 1
    for item, decision in zip(items, decisions, strict=True):
        if (
            decision.name
            and counts[item["before"]["type"], decision.name.casefold()] > 1
        ):
            decision = replace(
                decision,
                action="review",
                name=None,
                reasons=(*decision.reasons, "name_collision"),
            )
        yield decision


def decide_tracks(report, content, streams, observations=None) -> list[Decision]:
    """Use original UIDs. Keep even a proposed exclusion in the actual plan."""
    if content not in PROFILES:
        raise ValueError("unresolved content class")
    rules = PROFILES[content]
    items = [
        t for t in report["tracks"] if t["before"]["type"] in ("audio", "subtitles")
    ]
    if report["blockers"]:
        return [
            Decision(t["before"]["uid"], "review", ("inventory_blocked",))
            for t in items
        ]
    has_anchor = any(_retained_subtitle(t, rules) for t in items)
    results = []
    for item in items:
        uid = item["before"]["uid"]
        stream = streams[item["evidence"]["ffprobe_index"]]
        results.append(
            _decide(item, rules, stream, has_anchor, (observations or {}).get(uid))
        )
    return list(_avoid_collisions(items, results))
