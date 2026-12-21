"""Read-only comparison with the actual pyflows planner, reusing the same probe."""

from collections import Counter, defaultdict
from dataclasses import asdict

from .plan import plan_from_probe
from .probe import parse_probe_data
from .track_policy import decide_tracks


def _legacy_changes(track, outputs):
    if not outputs:
        return ["would_drop"]
    changes = []
    if not any(o.action == "copy" for o in outputs):
        changes.append("no_stream_copy")
    if len(outputs) > 1:
        changes.append("extra_output")
    if any((o.title_after or "") != track["name"] for o in outputs):
        changes.append("retitle")
    if any(o.default != track["flags"]["default_track"] for o in outputs):
        changes.append("default_change")
    if track["type"] == "subtitles":
        for flag in (
            "forced_track",
            "flag_hearing_impaired",
            "flag_commentary",
            "flag_visual_impaired",
            "flag_text_descriptions",
            "flag_original",
        ):
            if track["flags"][flag]:
                changes.append("reset_" + flag)
    if track["language_ietf"] and "-" in track["language_ietf"]:
        changes.append("region_at_risk")
    return changes


def compare_policy(path, inventory, profile, report, appendix=None):
    """Detailed ephemeral view. Never attach these suggestions to desired/operations."""
    probe = inventory["ffprobe"]
    streams = {s["index"]: s for s in probe["streams"]}
    hints = {o["uid"]: o for o in (appendix or {}).get("tracks", [])}
    decisions = decide_tracks(
        report, profile.normalization.content_class, streams, hints
    )
    legacy = plan_from_probe(str(path), parse_probe_data(probe), profile)
    outputs = defaultdict(list)
    for output in [*legacy.audio, *legacy.subtitles]:
        outputs[output.source_index].append(output)
    items = {t["before"]["uid"]: t for t in report["tracks"]}
    tracks = []
    for decision in decisions:
        item = items[decision.uid]
        track = item["before"]
        changes = []
        targets = None
        if not legacy.should_skip and not report["blockers"]:
            mapped = outputs[item["evidence"]["ffprobe_index"]]
            changes = _legacy_changes(track, mapped)
            targets = [asdict(output) for output in mapped]
        tracks.append(
            {
                "before": track,
                "proposal": asdict(decision),
                "legacy_changes": changes,
                "legacy_outputs": targets,
                "role_differences": item["evidence"]["role_differences"],
                "fast_hint": hints.get(decision.uid, {}).get("prediction"),
            }
        )
    return {
        "legacy_status": legacy.status,
        "blocked": bool(report["blockers"]),
        "pairs_for_review": len(report["duplicate_review"]["pairs"]),
        "pairs_truncated": report["duplicate_review"]["truncated"],
        "tracks": tracks,
    }


def policy_counts(comparison):
    """Only bounded counters go to SQLite, never names, UIDs, paths or dialogue."""
    actions, reasons, risks = Counter(), Counter(), Counter()
    for row in comparison["tracks"]:
        proposal = row["proposal"]
        kind = row["before"]["type"]
        actions[kind + "_" + proposal["action"]] += 1
        if proposal["name"]:
            actions[kind + "_rename"] += 1
        if proposal["language"] or proposal["language_ietf"]:
            actions[kind + "_retag"] += 1
        reasons.update(proposal["reasons"])
        risks.update(kind + "_" + key for key in row["legacy_changes"])
    files = Counter({"compared": 1, "legacy_" + comparison["legacy_status"]: 1})
    if comparison["blocked"]:
        files["blocked_mapping_or_plan"] += 1
    if comparison["pairs_truncated"]:
        files["pairs_truncated"] += 1
    if actions["subtitles_propose_removal"]:
        files["with_exclusions"] += 1
    if any(row["proposal"]["name"] for row in comparison["tracks"]):
        files["with_renames"] += 1
    if risks:
        files["legacy_differences"] += 1
    return {
        "policy_tracks": actions,
        "policy_reasons": reasons,
        "policy_files": files,
        "policy_pairs": {"for_review": comparison["pairs_for_review"]},
        "legacy_changes": risks,
    }
