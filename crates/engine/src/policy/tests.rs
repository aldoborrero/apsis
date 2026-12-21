use std::fmt::Write as _;

use super::*;

// Contract §6, including definitions that are unused by some libraries.
const EXAMPLE: &str = r#"
policy_version = 1

[libraries]
movies = "movies"
tv = "tv"
anime = "anime"
kids = "kids"
documentaries = "documentaries"

[templates.audio_parens]
scope = "audio"
text = "{language} ({codec} {layout})"

[templates.audio_dots]
scope = "audio"
text = "{language} • {codec} • {layout}"

[templates.sub_language]
scope = "subtitle"
text = "{language}"

[templates.sub_role]
scope = "subtitle"
text = "{language} ({role})"

[rules.hdr]
scope = "video"
priority = 100
when = "video.dynamic_range == 'hdr'"
action = { kind = "prefer_preserve" }

[rules.stereo_style]
scope = "audio"
priority = 10
when = "audio.codec == 'aac' && audio.channels == 2"
action = { kind = "use_title", template = "audio_dots" }

[rules.full_style]
scope = "subtitle"
priority = 10
when = "subtitle.role == 'full'"
action = { kind = "use_title", template = "sub_role" }

[rules.file_review]
scope = "file"
priority = 5
when = "file.container == 'matroska'"
action = { kind = "request_review", reason = "container_review" }

[profiles.base]
audio_order = ["en", "es-ES", "es-419", "es-MX"]
subtitle_order = ["es-ES", "en", "es-419", "es-MX"]
outside_subtitle_review = ["ja", "fr"]
coverage_variants = ["es-ES", "es-419", "es-MX"]
prefer_original_audio = true
audio_title = "audio_parens"
subtitle_title = "sub_language"
rules = ["hdr"]

[profiles.movies]
extends = "base"

[profiles.tv]
extends = "base"
rules = ["hdr", "stereo_style"]

[profiles.anime]
extends = "base"
audio_order = ["ja", "es-ES", "es-419", "es-MX", "en"]
subtitle_order = ["es-ES", "en", "ja", "es-419", "es-MX"]
outside_subtitle_review = ["fr"]
rules = ["hdr", "full_style"]

[profiles.kids]
extends = "tv"
audio_order = ["es-ES", "es-MX", "es-419", "en"]
prefer_original_audio = false
rules = ["hdr"]

[profiles.documentaries]
extends = "base"
outside_subtitle_review = []
rules = ["hdr", "file_review"]
"#;
const MIN: &str = "policy_version=1\nlibraries={main='x'}\n[profiles.x]\n";
fn parse(s: &str) -> Result<ResolvedDocument, StructureError> {
    resolve_document(s.as_bytes())
}

#[test]
fn five_libraries_share_one_resolution_with_field_and_list_provenance() {
    let doc = parse(EXAMPLE).unwrap();
    let lib = |key: &str| {
        doc.for_library(&LibraryId::try_from(key.to_owned()).unwrap())
            .unwrap()
    };
    assert_eq!(doc.libraries.len(), 5);
    assert_eq!(doc.profiles.len(), 6);
    assert_eq!(
        lib("movies").audio_title.value.as_ref().unwrap().as_str(),
        "audio_parens"
    );
    assert_eq!(lib("tv").rules.value[1].as_str(), "stereo_style");
    assert_eq!(lib("anime").audio_order.value[0].as_str(), "ja");
    let kids = lib("kids");
    assert_eq!(
        kids.lineage
            .iter()
            .map(ProfileId::as_str)
            .collect::<Vec<_>>(),
        ["base", "tv", "kids"]
    );
    assert!(!kids.prefer_original_audio.value);
    assert_eq!(kids.rules.value.len(), 1);
    assert_eq!(kids.rules.origin.as_ref().unwrap().as_str(), "kids");
    assert_eq!(
        kids.subtitle_order.origin.as_ref().unwrap().as_str(),
        "base"
    );
    let docs = lib("documentaries");
    assert_eq!(docs.outside_subtitle_review.value, []);
    assert_eq!(
        docs.outside_subtitle_review
            .origin
            .as_ref()
            .unwrap()
            .as_str(),
        "documentaries"
    );
    assert_eq!(docs.rules.value[1].as_str(), "file_review");
    assert!(doc.naming.languages.is_empty());
}

#[test]
fn defaults_and_empty_replacements_are_not_merged() {
    let doc = parse(MIN).unwrap();
    let p = &doc.profiles["x"];
    assert!(!p.prefer_original_audio.value && p.prefer_original_audio.origin.is_none());
    assert!(p.audio_title.value.is_none() && p.rules.value.is_empty());
    let doc = parse(&format!("{EXAMPLE}\n[profiles.child]\nextends='base'\naudio_order=[]\nsubtitle_order=[]\nrules=[]\ncoverage_variants=[]")).unwrap();
    let child = &doc.profiles["child"];
    assert!(
        child.audio_order.value.is_empty()
            && child.subtitle_order.value.is_empty()
            && child.rules.value.is_empty()
            && child.coverage_variants.value.is_empty()
    );
}

#[test]
fn bad_versions_duplicates_unknown_keys_and_positional_forms_fail_closed() {
    for input in [
        "",
        "policy_version=2",
        "policy_version='1'",
        "policy_version=1\npolicy_version=1",
        "policy_version: 1",
        "policy_version=1\nprofiles={x=[]}\nlibraries={}",
        "policy_version=1\nnaming=[]\nlibraries={}\nprofiles={}",
        "policy_version=1\nprofiles={}\nlibraries={}\napply=true",
    ] {
        assert!(parse(input).is_err(), "{input}");
    }
    for extra in [
        "set=[]",
        "rules=['a','a']",
        "[naming]\nextra={}",
        "[templates.t]\nscope='audio'\ntext=''\nallow=true",
        "[profiles.y]\nx='secret-text'",
        "outside_subtitle_review=['es-MX']",
        "subtitle_order=['es-ES']\noutside_subtitle_review=['spa']",
    ] {
        let err = parse(&format!("{MIN}{extra}")).unwrap_err();
        assert!(!format!("{err:?}{err}").contains("secret-text"));
    }
    assert_eq!(
        resolve_document(&[0xff]).unwrap_err().code,
        ErrorCode::InvalidDocument
    );
}

#[test]
fn ids_isolate_namespaces_and_all_references_are_checked() {
    let allowed = format!(
        "{MIN}rules=['x']\n[templates.x]\nscope='audio'\ntext='{{language}}'\n[rules.x]\nscope='audio'\npriority=-32768\nwhen='true'\naction={{kind='use_title',template='x'}}"
    );
    assert!(parse(&allowed).is_ok());
    for extra in [
        "extends='x'",
        "extends='missing'",
        "audio_title='missing'",
        "rules=['missing']",
        "[profiles.bad]\nextends='x'\n[profiles.orphan]\nextends='absent'",
        "[profiles.'bad.path']",
        "[profiles.Mixed]",
        "[profiles.1bad]",
        "[profiles.'']",
        "[templates.t]\nscope='audio'\ntext=''\n[profiles.y]\nsubtitle_title='t'",
    ] {
        assert!(parse(&format!("{MIN}{extra}")).is_err(), "{extra}");
    }
    assert!(parse(&MIN.replace("main='x'", "main='missing'")).is_err());
    assert!(parse(&format!("{MIN}[profiles.{}]", "a".repeat(49))).is_err());
    assert!(parse(&format!("{MIN}[profiles.{}]", "a".repeat(48))).is_ok());
    let err = parse(&format!("{MIN}extends='y'\n[profiles.y]\nextends='x'")).unwrap_err();
    assert_eq!(err.code, ErrorCode::Cycle);
}

#[test]
fn actions_are_exactly_one_and_match_scope_even_for_unreferenced_rules() {
    let rule = |scope: &str, action: &str| {
        format!(
            "{MIN}\n[templates.t]\nscope='audio'\ntext='{{language}}'\n[rules.r]\nscope='{scope}'\nwhen='true'\npriority=32767\naction={action}"
        )
    };
    for (scope, action) in [
        ("video", "{kind='prefer_preserve'}"),
        ("file", "{kind='request_review',reason='container_review'}"),
        (
            "subtitle",
            "{kind='request_review',reason='outside_preference'}",
        ),
        ("audio", "{kind='request_review',reason='manual_check'}"),
    ] {
        assert!(parse(&rule(scope, action)).is_ok());
    }
    for (scope, action) in [
        ("video", "{kind='prefer_preserve',extra=1}"),
        ("video", "{kind='prefer_preserve',reason='manual_check'}"),
        ("video", "{kind='request_review',reason='manual_check'}"),
        ("file", "{kind='request_review'}"),
        (
            "file",
            "{kind='request_review',reason='outside_preference'}",
        ),
        ("audio", "{kind='request_review',reason='container_review'}"),
        ("subtitle", "{kind='use_title',template='t'}"),
        ("audio", "{kind='use_title',template='absent'}"),
        (
            "audio",
            "{kind='use_title',template='t',reason='manual_check'}",
        ),
        ("file", "['request_review','manual_check']"),
        ("packet", "{kind='prefer_preserve'}"),
    ] {
        assert!(parse(&rule(scope, action)).is_err(), "{scope} {action}");
    }
    let good = rule("video", "{kind='prefer_preserve'}");
    for bad in [
        good.replace("32767", "32768"),
        good.replace("when='true'", "ord=1"),
        good.replace("priority=32767", ""),
        good.replace("scope='video'", ""),
        good.replace("when='true'", "when='true'\nset={}"),
    ] {
        assert!(parse(&bad).is_err());
    }
}

#[test]
fn tags_and_naming_are_exact_and_never_fill_missing_labels() {
    let s = format!(
        "{MIN}audio_order=['spa','spa-MX','es-419','es-ES','yue']\n[naming.languages]\nes-MX='Mi etiqueta'\n[naming.roles]\nsdh='Caption'\n[naming.codecs]\naac='AAC'"
    );
    let doc = parse(&s).unwrap();
    let tags = &doc.profiles["x"].audio_order.value;
    assert_eq!(
        tags.iter().map(Tag::as_str).collect::<Vec<_>>(),
        ["es", "es-MX", "es-419", "es-ES", "yue"]
    );
    assert_eq!(doc.naming.languages.get(&tags[0]), None);
    assert_eq!(doc.naming.languages[&tags[1]], "Mi etiqueta");
    for bad in [
        "es-mx",
        "es-999",
        "es-ZZ",
        "xxx",
        "EN",
        "es-Latn-MX",
        "es-MX-x-foo",
        "en_419",
        "es-",
    ] {
        assert!(Tag::try_from(bad.to_owned()).is_err());
    }
    for extra in [
        "audio_order=['en','eng']",
        "[naming.languages]\nes='A'\nspa='B'",
        "[naming.languages]\nxx='X'",
        "[naming.roles]\noriginal='Main'",
        "[naming.codecs]\nunknown='New'",
    ] {
        assert!(parse(&format!("{MIN}{extra}")).is_err());
    }
    for label in [
        "",
        " ",
        "  A",
        "{role}",
        "\\e[31m",
        "A\u{202e}B",
        "A\u{2066}B",
        "A\u{7f}B",
        "A\u{1b}B",
        "A$HOME",
        &"é".repeat(25),
    ] {
        assert!(parse(&format!("{MIN}[naming.roles]\nfull='{label}'")).is_err());
    }
    assert!(parse(&format!("{MIN}[naming.roles]\nfull='{}'", "é".repeat(24))).is_ok());
}

#[test]
fn rejects_map_spelling_for_enums_and_blames_only_validated_ids() {
    for (from, to, at) in [
        (
            "scope = \"audio\"",
            "scope = {audio={}}",
            "templates.audio_dots",
        ),
        (
            "reason = \"container_review\"",
            "reason = {container_review={}}",
            "rules.file_review",
        ),
    ] {
        let err = parse(&EXAMPLE.replace(from, to)).unwrap_err();
        assert_eq!(err.location, at);
    }
    let err = parse(&format!("{MIN}[profiles.'not a safe id']")).unwrap_err();
    assert_eq!(err.location, "profiles");
    assert_eq!(err.code, ErrorCode::InvalidKey);
}

#[test]
fn list_limits_apply_even_to_unused_definitions() {
    let tags: Vec<_> = "aa ab af ak am ar an hy as av ae ay az eu ba bm be bn bh bi bo bs br bg my ca cs ch ce cu cv kw cy da".split_whitespace().filter(|s| Tag::try_from((*s).to_string()).is_ok()).collect();
    assert!(tags.len() >= 33);
    for field in [
        "audio_order",
        "subtitle_order",
        "outside_subtitle_review",
        "coverage_variants",
    ] {
        for n in [32, 33] {
            let s = format!("{MIN}[profiles.unused]\n{field}={:?}", &tags[..n]);
            if n == 32 {
                assert!(parse(&s).is_ok());
            } else {
                assert_eq!(parse(&s).unwrap_err().code, ErrorCode::LimitExceeded);
            }
        }
    }
    for n in [32, 33] {
        let ids = (0..n).map(|i| format!("r{i}")).collect::<Vec<_>>();
        let mut s = format!("{MIN}[profiles.unused]\nrules={ids:?}\n[rules]\n");
        for id in ids {
            writeln!(
                s,
                "{id}={{scope='video',when='true',priority=0,action={{kind='prefer_preserve'}}}}"
            )
            .unwrap();
        }
        if n == 32 {
            assert!(parse(&s).is_ok());
        } else {
            assert_eq!(parse(&s).unwrap_err().code, ErrorCode::LimitExceeded);
        }
    }
}

#[test]
fn inheritance_depth_is_bounded_in_both_traversal_orders() {
    for reverse in [true, false] {
        let chain = |n: usize| {
            let mut s = "policy_version=1\nlibraries={}\n".to_owned();
            for i in 0..n {
                let j = if reverse { n - i - 1 } else { i };
                writeln!(s, "[profiles.p{j}]").unwrap();
                if i > 0 {
                    let parent = if reverse { j + 1 } else { j - 1 };
                    writeln!(s, "extends='p{parent}'").unwrap();
                }
            }
            s
        };
        assert!(parse(&chain(8)).is_ok());
        assert_eq!(parse(&chain(9)).unwrap_err().code, ErrorCode::LimitExceeded);
    }
}

#[test]
fn count_and_byte_limits_and_uncompiled_content() {
    let exact = format!("{MIN}#{}", "x".repeat(DOCUMENT_BYTES - MIN.len() - 1));
    assert!(parse(&exact).is_ok());
    assert_eq!(
        parse(&(exact + "x")).unwrap_err().code,
        ErrorCode::LimitExceeded
    );
    for (class, max, fields) in [
        ("profiles", 64, "{}"),
        ("libraries", 64, "'x'"),
        ("templates", 64, "{scope='audio', text='raw'}"),
        (
            "rules",
            128,
            "{scope='video',when='raw',priority=0,action={kind='prefer_preserve'}}",
        ),
    ] {
        let mut s = "policy_version=1\n".to_owned();
        if class != "profiles" {
            s.push_str("profiles={x={}}\n");
        }
        if class != "libraries" {
            s.push_str("libraries={}\n");
        }
        writeln!(s, "[{class}]").unwrap();
        for i in 0..max {
            writeln!(s, "x{i}={fields}").unwrap();
        }
        assert!(parse(&s).is_ok(), "{class}");
        write!(s, "extra={fields}").unwrap();
        assert_eq!(parse(&s).unwrap_err().code, ErrorCode::LimitExceeded);
    }
    for (max, base, replacement) in [
        (WHEN_BYTES, "video.dynamic_range == 'hdr'", "x"),
        (TEMPLATE_BYTES, "{language} ({codec} {layout})", "x"),
    ] {
        assert!(parse(&EXAMPLE.replace(base, &replacement.repeat(max))).is_ok());
        assert_eq!(
            parse(&EXAMPLE.replace(base, &replacement.repeat(max + 1)))
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
    }
}
