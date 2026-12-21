"""Optional dry-run appendix. No subprocess, inference or write path."""

import re
from pathlib import Path
from statistics import median

from . import ugiat

_REGIONS = {"es_ES": "es-es", "es_LATAM": "es-419"}
_FULL_WORDS = {
    "full",
    "completo",
    "completos",
    "spanish",
    "español",
    "es",
    "419",
    "spain",
    "españa",
    "castellano",
    "european",
    "latino",
    "latam",
    "latinoamericano",
    "latin",
    "america",
    "american",
}


def _individual(data, evidence):
    windows = data["windows"]
    prediction, reason = ugiat.aggregate(windows)
    region = _REGIONS.get(prediction)
    conflicts = []
    if evidence["language"] == "conflict":
        conflicts.append("metadata_conflict")
    if region:
        if evidence["region_tag"] not in (None, region):
            conflicts.append("region_tag")
        if any(h != region for h in evidence["region_hints"]):
            conflicts.append("title_hint")
        if data["baseline"]["hint"] not in (None, region):
            conflicts.append("lexical_hint")
    return dict(
        status="observed" if prediction else "abstain",
        prediction=prediction,
        reason=reason,
        contradictions=conflicts,
        **data,
    )


def _full(item):
    # No default inference from absent flags or from a generic language name.
    track = item["before"]
    words = set(re.findall(r"[^\W_]+", track["name"].casefold()))
    return (
        track["flags"]["enabled_track"]
        and item["evidence"]["roles"] == ["full"]
        and not item["evidence"]["role_differences"]
        and words <= _FULL_WORDS
    )


def _compare(uids, items, results):
    tracks = [items[uid] for uid in uids]
    observations = [results[uid] for uid in uids]
    if {t["evidence"]["region_tag"] for t in tracks} != {"es-es", "es-419"}:
        return {"reason": "distinct_regional_tags_required"}
    if (
        not all(_full(t) for t in tracks)
        or len({t["before"]["codec"] for t in tracks}) != 1
    ):
        return {"reason": "matching_full_roles_and_format_required"}
    if any(r.get("contradictions") for r in observations):
        return {"reason": "contradiction"}
    if any(
        not r.get("prediction") or not all(w["probabilities"] for w in r["windows"])
        for r in observations
    ):
        return {"reason": "three_agreeing_windows_required"}
    medians = [
        median(w["probabilities"]["es_ES"] for w in r["windows"]) for r in observations
    ]
    return {
        "reason": "review_only",
        "median_es_ES": medians,
        "higher_uid": uids[medians.index(max(medians))],
        "gap": abs(medians[0] - medians[1]),
    }


def _title_observation(uids, items, results):
    """Describe a title-selected comparison, never a second classification."""
    tracks = [items[uid]["before"] for uid in uids]
    if (
        len({t["codec"] for t in tracks}) != 1
        or len({t["flags"]["flag_original"] for t in tracks}) != 1
    ):
        return None
    hints, medians, individual = [], [], []
    for uid, track in zip(uids, tracks):
        evidence = items[uid]["evidence"]
        words = set(re.findall(r"[^\W_]+", track["name"].casefold()))
        if (
            evidence["language"] not in ("es", "es-es", "es-419")
            or len(evidence["region_hints"]) != 1
            or (track["language_ietf"] or "").lower()
            not in ("", "es", "es-es", "es-419")
            or not track["flags"]["enabled_track"]
            or evidence["roles"] not in (["full"], ["unspecified"])
            or evidence["role_differences"]
            or not words
            <= _FULL_WORDS | {"latina", "latinoamericana", "completa", "completas"}
        ):
            return None
        hint = evidence["region_hints"][0]
        if evidence["region_tag"] not in (None, hint):
            return None
        observation = results[uid]
        windows = observation.get("windows", [])
        if len(windows) != 3 or not all(w["probabilities"] for w in windows):
            return None
        hints.append(hint)
        medians.append(median(w["probabilities"]["es_ES"] for w in windows))
        predicted = _REGIONS.get(observation["prediction"])
        individual.append(
            "abstain" if not predicted else "agree" if predicted == hint else "disagree"
        )
    if set(hints) != {"es-es", "es-419"}:
        return None
    # Signed in title order, not file order. A tie must not pick the first UID.
    delta = medians[hints.index("es-es")] - medians[hints.index("es-419")]
    return {
        "uids": uids,
        "title_hints": hints,
        "median_es_ES": medians,
        "delta_es_ES": delta,
        "higher_uid": uids[medians.index(max(medians))] if delta else None,
        "concordance": "agree" if delta > 0 else "disagree" if delta < 0 else "tie",
        "individual_vs_title": individual,
        "both_named_full": all(
            items[uid]["evidence"]["roles"] == ["full"] for uid in uids
        ),
        "coverage": "unverified",
    }


def evidence_report(source, inventory, plan, config, *, on_lookup=None):
    """Use only the actual probed input, never a library name or original path."""
    try:
        spans, bindings = ugiat.bindings(inventory, source, config.window_seconds)
        ugiat.require(bindings, "no_eligible_subtitles")
        ugiat.require(len(bindings) <= 16, "track_limit")
        secret = ugiat.read_secret(config.key_file)
        items = {t["before"]["uid"]: t for t in plan["tracks"]}
        results = {}
        identity = inventory["source_identity"]
        for index, binding in bindings.items():
            uid = binding[0]
            evidence = items[uid]["evidence"]
            ugiat.require(evidence["ffprobe_index"] == binding[1], "ambiguous_mapping")
            path = ugiat.cache_path(
                Path(config.cache_dir),
                identity,
                index,
                spans,
                config.window_seconds,
                binding,
            )
            if on_lookup is not None:
                on_lookup(path.name)
            try:
                observed = _individual(
                    ugiat.signed_entry(path, spans, secret), evidence
                )
            except ugiat.Failure as exc:
                observed = {"status": "abstain", "reason": str(exc)}
            results[uid] = dict(uid=uid, index=index, **observed)
        ugiat.require(ugiat.source_identity(source) == identity, "source_changed")
        pairs, title_comparisons = [], []
        for pair in plan["duplicate_review"]["pairs"]:
            uids = pair["uids"]
            if all(uid in results for uid in uids):
                pairs.append(dict(uids=uids, **_compare(uids, items, results)))
                comparison = _title_observation(uids, items, results)
                if comparison is not None:
                    title_comparisons.append(comparison)
        return {
            "status": "review_only",
            "model_revision": ugiat.MODEL_REV,
            "policy": ugiat.POLICY,
            **ugiat.mapping_diagnostics(inventory),
            "tracks": list(results.values()),
            "pairs": pairs,
            "title_comparisons": title_comparisons,
        }
    except ugiat.Failure as exc:
        return {"status": "abstain", "reason": str(exc)}
    except OSError:
        return {"status": "abstain", "reason": "unsafe_or_unreadable"}
