"""Pure, read-only subtitle review. No inferred labels are write authority."""

import re
from itertools import combinations


# ISO 639-1 followed by ISO 639-2/T and (where different) /B. From
# iso-codes 4.20.1 iso_639-2.json; no runtime locale database dependency.
_ALIASES = {}
for _entry in """
aa:aar ab:abk af:afr ak:aka am:amh ar:ara an:arg as:asm av:ava ae:ave ay:aym
az:aze ba:bak bm:bam be:bel bn:ben bi:bis bo:bod,tib bs:bos br:bre bg:bul
ca:cat cs:ces,cze ch:cha ce:che cu:chu cv:chv kw:cor co:cos cr:cre cy:cym,wel
da:dan de:deu,ger dv:div dz:dzo el:ell,gre en:eng eo:epo et:est eu:eus,baq
ee:ewe fo:fao fa:fas,per fj:fij fi:fin fr:fra,fre fy:fry ff:ful gd:gla ga:gle
gl:glg gv:glv gn:grn gu:guj ht:hat ha:hau he:heb hz:her hi:hin ho:hmo hr:hrv
hu:hun hy:hye,arm ig:ibo io:ido ii:iii iu:iku ie:ile ia:ina id:ind ik:ipk
is:isl,ice it:ita jv:jav ja:jpn kl:kal kn:kan ks:kas ka:kat,geo kr:kau kk:kaz
km:khm ki:kik rw:kin ky:kir kv:kom kg:kon ko:kor kj:kua ku:kur lo:lao la:lat
lv:lav li:lim ln:lin lt:lit lb:ltz lu:lub lg:lug mh:mah ml:mal mr:mar
mk:mkd,mac mg:mlg mt:mlt mn:mon mi:mri,mao ms:msa,may my:mya,bur na:nau nv:nav
nr:nbl nd:nde ng:ndo ne:nep nl:nld,dut nn:nno nb:nob no:nor ny:nya oc:oci
oj:oji or:ori om:orm os:oss pa:pan pi:pli pl:pol pt:por ps:pus qu:que rm:roh
ro:ron,rum rn:run ru:rus sg:sag sa:san si:sin sk:slk,slo sl:slv se:sme sm:smo
sn:sna sd:snd so:som st:sot es:spa sq:sqi,alb sc:srd sr:srp ss:ssw su:sun
sw:swa sv:swe ty:tah ta:tam tt:tat te:tel tg:tgk tl:tgl th:tha ti:tir to:ton
tn:tsn ts:tso tk:tuk tr:tur tw:twi ug:uig uk:ukr ur:urd uz:uzb ve:ven vi:vie
vo:vol wa:wln wo:wol xh:xho yi:yid yo:yor za:zha zh:zho,chi zu:zul
""".split():
    _short, _codes = _entry.split(":")
    for _code in _codes.split(","):
        _ALIASES[_code] = _short


def canonical_code(code):
    return _ALIASES.get(code.lower(), code.lower())


def base_language(code):
    return canonical_code(code.split("-", 1)[0])


_REGIONS = {
    "es-es": r"\b(?:castellano|spain|españa|european|es[-_]es)\b",
    "es-419": r"\b(?:latino|latina|latam|latin america[n]?|latinoamerican[oa]|es[-_]419)\b",
}
_LANG_NAMES = {
    "ja": r"\b(?:japanese|japonés|日本語)\b",
    "en": r"\b(?:english|inglés)\b",
    "es": r"\b(?:spanish|español)\b",
}
_ROLES = {
    "forced": ("forced_track", r"forced|forzad[oa]s?"),
    "sdh": ("flag_hearing_impaired", r"sdh|hi|hearing[ -]impaired|sordos|cc"),
    "visual_impaired": (
        "flag_visual_impaired",
        r"visually impaired|audio description|audiodescripción",
    ),
    "description": (
        "flag_text_descriptions",
        r"(?<!audio )(?:text )?descriptions?|descripciones de texto",
    ),
    "commentary": ("flag_commentary", r"commentary|comentarios"),
    # No Matroska signs/songs bit; neither implies forced.
    "signs": (None, r"signs|carteles|letreros"),
    "songs": (None, r"songs|canciones"),
}


def language_evidence(p):
    legacy = base_language(p.get("language") or "und")
    tag = (p.get("language_ietf") or "").lower()
    primary = base_language(tag)
    name = p.get("track_name") or ""
    lang = primary or legacy
    region = tag if tag in _REGIONS else None
    hints = [
        key
        for key, pattern in _REGIONS.items()
        if lang == "es" and re.search(pattern, name, re.I)
    ]
    tag_conflict = primary not in ("", "und") and legacy not in ("und", primary)
    region_conflict = len(hints) > 1 or (region and hints and region not in hints)
    name_conflict = lang != "und" and any(
        code != lang and re.search(pattern, name, re.I)
        for code, pattern in _LANG_NAMES.items()
    )
    if tag_conflict or region_conflict or name_conflict:
        lang = "conflict"
    elif region:
        lang = region
    return {"language": lang, "region_tag": region, "region_hints": hints}


def role_evidence(p):
    roles, differences = [], []
    name = p.get("track_name") or ""
    for role, (flag, pattern) in _ROLES.items():
        named = bool(re.search(rf"\b(?:{pattern})\b", name, re.I))
        marked = bool(flag and p.get(flag))
        if marked:
            roles.append(flag)
        if named:
            roles.append(role)
        if named != marked:
            differences.append(f"{role}:" + ("title_only" if named else "flag_only"))
    if re.search(r"\b(?:full|complet[oa]s?)\b", name, re.I):
        roles.append("full")
        if p.get("forced_track"):
            differences.append("full:forced_flag")
    return {"roles": roles or ["unspecified"], "role_differences": differences}


# Experimental lexical cues, not a trained classifier. Count distinct markers,
# never frequency, and never return excerpts. Deliberately abstain on mixtures.
_MARKERS = {
    "es-es": {"vosotros", "vosotras", "tenéis", "podéis", "queréis", "sois"},
    "es-419": {"vos", "tenés", "podés", "querés", "che", "órale"},
}


def spanish_text_hint(texts):
    words = {
        word for text in texts for word in re.findall(r"[^\W\d_]+", text.casefold())
    }
    counts = {region: len(words & markers) for region, markers in _MARKERS.items()}
    observed = [key for key, count in counts.items() if count]
    hint = observed[0] if len(observed) == 1 and counts[observed[0]] >= 3 else None
    reason = "lexical_only" if hint else "insufficient"
    return {
        "hint": hint,
        "distinct_markers": counts,
        "reason": "mixed" if len(observed) > 1 else reason,
    }


def _compare(left, right):
    if not left or not right:
        return "unknown"
    return "same" if left == right else "different"


def _time_coverage(intervals):
    """Union of occupied time, independent of how captions are split."""
    merged = []
    for start, end in sorted(intervals):
        if merged and start <= merged[-1][1]:
            merged[-1] = (merged[-1][0], max(end, merged[-1][1]))
        else:
            merged.append((start, end))
    return merged


def subtitle_review(tracks, evidence, samples=None):
    """Group by source base language only. Optional samples are offline inputs.

    UID -> {edition: str, complete: bool, cues: [(start_ms, end_ms, text)]}.
    Complete means caller-attested, not verified. Exact intervals do not prove
    semantic coverage, styling or sync. No dialogue or edition labels escape.
    """
    groups, cues, hints = {}, {}, {}
    samples = samples or {}
    for track in tracks:
        if track["type"] != "subtitles":
            continue
        uid = track["uid"]
        lang = base_language(evidence[uid]["language"])
        if lang in ("und", "conflict", "mul", "zxx", "mis"):
            continue
        groups.setdefault(lang, []).append(track)
        sample = samples.get(uid, {})
        items = sample.get("cues")
        if not items or not track["codec"].startswith("S_TEXT/"):
            continue
        if not all(
            type(a) is int
            and type(b) is int
            and 0 <= a < b
            and isinstance(text, str)
            and text.strip()
            for a, b, text in items
        ):
            continue
        texts = [text for _, _, text in items]
        if lang == "es":
            hints[uid] = spanish_text_hint(texts)
        if sample.get("complete") is True:
            intervals = [(a, b) for a, b, _ in items]
            cues[uid] = (texts, intervals, _time_coverage(intervals))

    pairs = []
    for group in groups.values():
        for left, right in combinations(group, 2):
            if len(pairs) == 100:
                return {"pairs": pairs, "truncated": True, "text_hints": hints}
            a, b = left["uid"], right["uid"]
            text_a, times_a, span_a = cues.get(a, (None, None, None))
            text_b, times_b, span_b = cues.get(b, (None, None, None))
            roles = (evidence[a]["roles"], evidence[b]["roles"])
            role_match = "unknown" if ["unspecified"] in roles else _compare(*roles)
            pairs.append(
                {
                    "uids": [a, b],
                    "action": "keep_both",
                    "format": _compare(left["codec"], right["codec"]),
                    "role_signals": role_match,
                    "region": _compare(
                        evidence[a]["region_tag"], evidence[b]["region_tag"]
                    ),
                    "edition": _compare(
                        samples.get(a, {}).get("edition"),
                        samples.get(b, {}).get("edition"),
                    ),
                    "cue_text": _compare(text_a, text_b),
                    "cue_intervals": _compare(times_a, times_b),
                    "time_coverage": _compare(span_a, span_b),
                    "semantic_coverage": "unverified",
                }
            )
    return {"pairs": pairs, "truncated": False, "text_hints": hints}
