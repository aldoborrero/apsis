"""Offline aggregate only. Never print track names, individual rows or previous labels."""

import json
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from _engine.review import language_evidence, role_evidence  # noqa: E402


def summarize(rows):
    variants, tracks = Counter(), Counter()
    for row in rows:
        _, iso, tag, title, forced, hearing, _, _ = row["fields"]
        p = dict(
            language=iso,
            language_ietf=tag,
            track_name=title,
            forced_track=forced,
            flag_hearing_impaired=hearing,
        )
        lang = language_evidence(p)
        keys = ["total"]
        if lang["language"] in ("conflict", "und", "es", "es-es", "es-419"):
            keys.append(lang["language"])
        if lang["region_hints"] and not lang["region_tag"]:
            keys.append("title_hint_without_tag")
        # Only these two flags were captured; don't assume absent flags are false.
        keys.extend(
            d
            for d in role_evidence(p)["role_differences"]
            if d.startswith(("forced:", "sdh:"))
        )
        variants.update(keys)
        tracks.update({key: row["count"] for key in keys})
    return {"variants": variants, "weighted_tracks": tracks}


if __name__ == "__main__":
    print(
        json.dumps(
            summarize(json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))),
            sort_keys=True,
            indent=2,
        )
    )
