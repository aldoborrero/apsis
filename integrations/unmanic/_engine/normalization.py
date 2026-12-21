"""Pure v1 preview. No executable route, including for proposed encodes."""

from copy import deepcopy

from .config import ProfileConfig
from .review import language_evidence, role_evidence, subtitle_review


# Matroska effective defaults, not ffmpeg's synthetic first-track default.
_FLAGS = {
    "enabled_track": True,
    "default_track": True,
    "forced_track": False,
    "flag_hearing_impaired": False,
    "flag_visual_impaired": False,
    "flag_text_descriptions": False,
    "flag_original": False,
    "flag_commentary": False,
}
_LANG = {"spa": "es", "eng": "en", "jpn": "ja"}


def _verified_changes(p, facts):
    """Return a compatible patch or None on conflicting evidence."""
    patch = {}
    name = facts.get("name")
    if not p.get("track_name") and isinstance(name, str) and name.strip():
        patch["name"] = name
    code, tag = facts.get("language"), facts.get("language_ietf")
    if code or tag:
        if not (
            code in _LANG
            and tag in (_LANG[code], "es-ES", "es-419")
            and tag.split("-")[0] == _LANG[code]
            and p.get("language", "und") in ("und", code)
            and p.get("language_ietf", "und").lower() in ("und", tag.lower())
        ):
            return None
        patch.update(language=code, language_ietf=tag)
    candidate = dict(p, **patch)
    if "name" in patch:
        candidate["track_name"] = patch["name"]
    if language_evidence(candidate)["language"] == "conflict":
        return None
    return patch


def _snapshot(track):
    p = track["properties"]
    return {
        "uid": p["uid"],
        "name": p.get("track_name", ""),
        "language": p.get("language"),
        "language_ietf": p.get("language_ietf"),
        "flags": {key: p.get(key, default) for key, default in _FLAGS.items()},
        "codec": p["codec_id"],
        "type": track["type"],
    }


def plan_normalization(
    inventory, policy: ProfileConfig, trusted_metadata=None, *, review_samples=None
):
    """Return a logical target, never a modified probe or ffmpeg map.

    Trusted input is reserved for an upstream verifier: a single confirmed
    movie/episode + edition binding to this segment UID. Neither hook supplies
    one. Track facts are keyed by Matroska UID, never position or tool ID.
    """
    config = policy.normalization
    if config.mode != "dry_run":
        raise ValueError("normalization is not enabled")
    mkv = inventory["mkv"]
    segment = mkv["container"]["properties"]
    trusted = trusted_metadata or {}
    warnings, operations, alternatives = [], [], []
    blockers = list(inventory["blockers"])
    trailing = inventory["headers"].get("trailing_zero_bytes", 0)
    if trailing:
        warnings.append("trailing_zero_padding")
    if not (
        trusted.get("exact_edition") is True
        and segment.get("segment_uid")
        and segment["segment_uid"] == trusted.get("segment_uid")
    ):
        if trusted:
            warnings.append("unbound_metadata")
        trusted = {}
    title = segment.get("title", "")
    target = trusted.get("title")
    if isinstance(target, str) and target.strip() and target != title:
        operations.append({"code": "segment_title", "before": title, "after": target})
        title = target
    tracks = mkv["tracks"]
    headers = {t["uid"]: t for t in inventory["headers"]["tracks"]}
    before = [_snapshot(t) for t in tracks]
    desired = deepcopy(before)
    evidence = {}
    subtitles = []
    videos = []
    streams = {s["index"]: s for s in inventory["ffprobe"]["streams"]}
    for pos, track in enumerate(tracks):
        p = track["properties"]
        uid = p["uid"]
        presence = headers.get(uid, {})
        p = dict(p)
        for field in ("language", "language_ietf"):
            if not presence.get(field):
                p.pop(field, None)
                before[pos][field] = desired[pos][field] = None
            elif not p.get(field):
                blockers.append(f"missing_{field}:{uid}")
        language = language_evidence(p)
        lang = language["language"]
        facts = trusted.get("tracks", {}).get(uid, {})
        evidence[uid] = {
            **language,
            **role_evidence(p),
            "missing_language": not (p.get("language") or p.get("language_ietf")),
            "mkvmerge_id": track["id"],
            "ffprobe_index": inventory["mapping"].get(uid),
        }
        if lang == "conflict":
            warnings.append(f"language_conflict:{uid}")
        elif facts:
            patch = _verified_changes(p, facts)
            if patch is None:
                warnings.append(f"conflicting_track_facts:{uid}")
                lang = "conflict"
            else:
                desired[pos].update(patch)
                lang = language_evidence(dict(p, **patch))["language"]
        if before[pos] != desired[pos]:
            operations.append({"code": "verified_track_metadata", "uid": uid})
        if track["type"] == "video":
            videos.append(uid)
        elif track["type"] == "subtitles":
            subtitles.append((pos, uid, lang))
            if evidence[uid]["role_differences"]:
                warnings.append(f"role_review:{uid}")
            if lang == "ja" and config.content_class != "anime":
                # No approved exception/last/default policy yet. Even positively
                # identified tracks stay in the target until review.
                warnings.append(f"japanese_exclusion_review:{uid}")
                alternatives.append(
                    {
                        "uid": uid,
                        "reason": "protected_japanese",
                        "last": sum(t["type"] == "subtitles" for t in tracks) == 1,
                        "flags": before[pos]["flags"],
                    }
                )
            elif lang in ("es", "und", "conflict"):
                warnings.append(f"uncertain_subtitle:{uid}")
        elif track["type"] != "audio":
            blockers.append(f"unknown_track:{uid}")

    before_by_uid = {t["uid"]: t for t in before}
    spain = [uid for _, uid, lang in subtitles if lang == "es-es"]
    for _, uid, lang in subtitles:
        if lang == "es-419":
            possible = [
                other
                for other in spain
                if evidence[other]["roles"] == evidence[uid]["roles"]
                and not evidence[other]["role_differences"]
                and not evidence[uid]["role_differences"]
                and before_by_uid[other]["codec"] == before_by_uid[uid]["codec"]
            ]
            alternatives.append(
                {
                    "uid": uid,
                    "reason": "coverage_unverified"
                    if possible
                    else "regional_fallback",
                    "possible_pairs": possible,
                }
            )
    priority = {"es-es": 0, "es-419": 1, "en": 2}
    if config.content_class == "anime":
        priority["ja"] = 3
    ordered = sorted(subtitles, key=lambda item: priority.get(item[2], 4))
    # Replace subtitle slots only; leave every video/audio at its original slot.
    sorted_tracks = [desired[pos] for pos, _, _ in ordered]
    for (pos, _, _), target_track in zip(subtitles, sorted_tracks):
        desired[pos] = target_track
    if ordered != subtitles:
        operations.append(
            {
                "code": "subtitle_order",
                "before": [t["uid"] for t in before],
                "after": [t["uid"] for t in desired],
            }
        )
    route = "remux" if ordered != subtitles else "metadata" if operations else "noop"
    if not videos:
        blockers.append("missing_video")
    elif videos[0] in inventory["mapping"]:
        uid = videos[0]
        stream = streams[inventory["mapping"][uid]]
        if stream["codec_name"] not in policy.video.skip_codecs:
            dv = any(
                "dovi" in s.get("side_data_type", "").lower()
                or "dolby vision" in s.get("side_data_type", "").lower()
                for s in stream.get("side_data_list", [])
            )
            hdr = stream.get("color_transfer") in ("smpte2084", "arib-std-b67") or dv
            if hdr and policy.video.hdr_policy == "copy":
                warnings.append("hdr_copy")
            elif hdr or stream.get("closed_captions") or len(videos) > 1:
                blockers.append("unsafe_video_encode")
            else:
                operations.append(
                    {"code": "video_encode", "uid": uid, "codec": policy.video.codec}
                )
                video_track = next(t for t in desired if t["uid"] == uid)
                video_track["codec"] = {"hevc": "V_MPEGH/ISO/HEVC", "av1": "V_AV1"}[
                    policy.video.codec
                ]
                route = "existing_encode"
    by_uid = {t["uid"]: t for t in desired}
    return {
        "classification": "blocked" if blockers else route,
        "desired": {
            "title": title,
            "tracks": desired,
            "preserve_from_source": [
                "tags",
                "chapters",
                "editions",
                "attachments",
                "links",
                "timing",
                "side_data",
                "unmodified_track_properties",
            ],
        },
        "tracks": [
            {"before": t, "after": by_uid[t["uid"]], "evidence": evidence[t["uid"]]}
            for t in before
        ],
        "operations": operations,
        "reasons": [] if blockers else [op["code"] for op in operations],
        "alternatives": alternatives,
        "duplicate_review": subtitle_review(before, evidence, review_samples),
        "warnings": warnings,
        "trailing_zero_bytes": trailing,
        "blockers": blockers,
        "unverified": list(inventory["unverified"]),
    }
