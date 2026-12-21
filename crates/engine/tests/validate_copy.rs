//! Opt in explicitly: CPU only, local `MKVToolNix` + `FFmpeg` on PATH. Creates
//! every input from constants in an exclusive private directory and removes it.
#![cfg(unix)]

use std::fs::{self, DirBuilder, File};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use apsis_engine::media::{
    execution::MetadataEdit,
    inventory, languages,
    model::{Advice, Capture, LibraryKind, Manifest, PolicyResult, SourceIdentity},
    policy, preservation,
    validation::{NotProven, validate_copy},
};
use serde_json::json;

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let d = std::env::temp_dir().join(format!("apsis-validate-copy-{}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&d).unwrap();
        Self(d)
    }
    fn run(&self, tool: &str, args: &[&str]) -> String {
        let out = Command::new(tool)
            .args(args)
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &self.0)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "fixture {tool}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn source(path: &Path) -> SourceIdentity {
    identity(&path.metadata().unwrap())
}

fn identity(m: &fs::Metadata) -> SourceIdentity {
    let nanos = |s: i64, ns: i64| i128::from(s) * 1_000_000_000 + i128::from(ns);
    SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.size(),
        mtime_ns: nanos(m.mtime(), m.mtime_nsec()),
        ctime_ns: nanos(m.ctime(), m.ctime_nsec()),
    }
}

fn observe(d: &Scratch, name: &str) -> Manifest {
    let path = d.path(name);
    let identity = source(&path);
    // Test harness only: private fixture names with no concurrent writer.
    let mk = d.run("mkvmerge", &["--output-charset", "UTF-8", "-J", name]);
    let ff = d.run(
        "ffprobe",
        &[
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "matroska,webm",
            "-show_format",
            "-show_streams",
            "-show_chapters",
            "-of",
            "json",
            "-i",
            name,
        ],
    );
    assert_eq!(identity, source(&path));
    let inv = inventory::build_inventory(
        Capture {
            source: &identity,
            json: &mk,
        },
        Capture {
            source: &identity,
            json: &ff,
        },
    )
    .unwrap();
    assert!(inv.blockers.is_empty(), "{:?}", inv.blockers);
    preservation::manifest(inv)
}

// A single generated ordinary English ASS is the only requested UID. Exercise
// the existing policy on each real capture, not a precomputed `is_noop = true`.
// This fixed-fixture adapter is not the executor's authorization boundary.
fn fixture_projection(m: &Manifest) -> Option<Vec<MetadataEdit>> {
    let inv = &m.inventory;
    let uid = inv
        .tracks
        .iter()
        .find(|t| t.mkvmerge.0["properties"]["codec_id"] == "S_TEXT/ASS")?
        .uid?;
    let PolicyResult::Advisory { by_uid } =
        policy::advise(inv, &languages::analyze_languages(inv), LibraryKind::Movie).result
    else {
        return None;
    };
    let Advice::Keep {
        name,
        language,
        language_ietf,
    } = &by_uid.get(&uid)?.advice
    else {
        return None;
    };
    Some(
        if name.is_none() && language.is_none() && language_ietf.is_none() {
            vec![]
        } else {
            vec![MetadataEdit {
                uid,
                name: name.clone(),
                language: language.clone(),
                language_ietf: language_ietf.clone(),
            }]
        },
    )
}

fn subtitles_and_video(d: &Scratch) {
    fs::write(d.path("text.ass"), "[Script Info]\nScriptType: v4.00+\nPlayResX: 64\nPlayResY: 64\n[V4+ Styles]\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:00.00,0:00:00.10,Default,,0,0,0,,TEST\n").unwrap();
    // One PGS display set (PCS/WDS/PDS/ODS/END), not an external sample.
    let mut sup = Vec::new();
    for (kind, data) in [
        (22, "00400040200001800000010000000000000000"),
        (23, "01000000000000400040"),
        (20, "00000010808000"),
        (21, "000000c00000080001000101000000"),
        (128, ""),
    ] {
        sup.extend_from_slice(b"PG");
        sup.extend_from_slice(&9000_u32.to_be_bytes());
        sup.extend_from_slice(&9000_u32.to_be_bytes());
        sup.push(kind);
        sup.extend_from_slice(&u16::try_from(data.len() / 2).unwrap().to_be_bytes());
        for i in (0..data.len()).step_by(2) {
            sup.push(u8::from_str_radix(&data[i..i + 2], 16).unwrap());
        }
    }
    fs::write(d.path("tiny.sup"), sup).unwrap();
    fs::write(
        d.path("chapter.txt"),
        b"CHAPTER01=00:00:00.000\nCHAPTER01NAME=Opening\n",
    )
    .unwrap();
    fs::write(d.path("font.ttf"), b"Synthetic attachment bytes").unwrap();
    d.run(
        "ffmpeg",
        &[
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x64:r=5:duration=1",
            "-threads",
            "1",
            "-c:v",
            "mpeg4",
            "video.mkv",
        ],
    );
    d.run(
        "mkvmerge",
        &[
            "-q",
            "-o",
            "source.mkv",
            "--chapters",
            "chapter.txt",
            "--attachment-mime-type",
            "font/ttf",
            "--attach-file",
            "font.ttf",
            "--colour-transfer-characteristics",
            "0:16",
            "video.mkv",
            "--language",
            "0:en",
            "text.ass",
            "--language",
            "0:es-MX",
            "--forced-display-flag",
            "0:1",
            "tiny.sup",
        ],
    );
    // Complete fixture construction using the editor's Track header encoding;
    // a first rewrite can otherwise narrow an unrelated video's integer widths.
    d.run(
        "mkvpropedit",
        &["source.mkv", "--edit", "track:v1", "--set", "name=Picture"],
    );
}

fn metadata_negatives(a: &Manifest, b: &Manifest, edits: &[MetadataEdit]) {
    let check = |m: &Manifest| {
        validate_copy(a, m, edits, None, |s| {
            Some(if s.inventory.source == a.inventory.source {
                edits.to_owned()
            } else {
                Vec::new()
            })
        })
    };
    let changed = |m: &Manifest| {
        assert!(matches!(
            check(m),
            Err(NotProven::InventoryBlocked | NotProven::MetadataDifference)
        ));
    };
    assert_eq!(check(b), Err(NotProven::NoContentEvidence));
    let (mut incomplete_before, mut incomplete_after) = (a.clone(), b.clone());
    incomplete_before.inventory.ffprobe.0.remove("chapters");
    incomplete_after.inventory.ffprobe.0.remove("chapters");
    assert_eq!(
        validate_copy(
            &incomplete_before,
            &incomplete_after,
            edits,
            None,
            fixture_projection
        ),
        Err(NotProven::InventoryBlocked)
    );
    let mut m = b.clone();
    m.unverified.clear();
    assert_eq!(check(&m), Err(NotProven::InventoryBlocked));
    let mut m = b.clone();
    m.inventory
        .blockers
        .push(apsis_engine::media::model::Blocker {
            code: apsis_engine::media::model::BlockerCode::MissingEvidence,
            uid: None,
            field: "ffprobe.chapters".into(),
        });
    assert_eq!(check(&m), Err(NotProven::InventoryBlocked));
    let mut m = b.clone();
    m.inventory.streams[1].ffprobe.0.get_mut("tags").unwrap()["title"] = json!("other");
    changed(&m);
    let mut m = b.clone();
    m.inventory.tracks.swap(1, 2);
    changed(&m);
    let mut m = b.clone();
    m.inventory.tracks.remove(2);
    assert!(matches!(
        check(&m),
        Err(NotProven::InventoryBlocked | NotProven::MetadataDifference)
    ));
    for (row, key, value) in [
        (2, "forced_track", json!(false)),
        (2, "language_ietf", json!("es-ES")),
        (1, "track_name", json!("wrong")),
        (1, "future_vendor_flag", json!(null)),
    ] {
        let mut m = b.clone();
        m.inventory.tracks[row]
            .mkvmerge
            .0
            .get_mut("properties")
            .unwrap()[key] = value;
        changed(&m);
    }
    for (field, value) in [
        ("color_transfer", json!("bt709")),
        (
            "side_data_list",
            json!([{"side_data_type":"DOVI configuration record", "dv_profile":8}]),
        ),
    ] {
        let mut m = b.clone();
        m.inventory.streams[0].ffprobe.0.insert(field.into(), value);
        changed(&m);
    }
    let mut m = b.clone();
    m.inventory.ffprobe.0.get_mut("chapters").unwrap()[0]["tags"]["title"] = json!("Different");
    changed(&m);
    let mut m = b.clone();
    m.inventory.mkvmerge.0.get_mut("attachments").unwrap()[0]["properties"]["uid"] = json!(1);
    changed(&m);
    assert_eq!(
        validate_copy(a, b, edits, None, |_| Some(edits.to_owned())),
        Err(NotProven::NotIdempotent)
    );
    assert_eq!(
        validate_copy(a, b, edits, None, |_| None),
        Err(NotProven::ProjectionUnavailable)
    );
    assert_eq!(
        validate_copy(a, a, edits, None, fixture_projection),
        Err(NotProven::SourceMismatch)
    );
}

fn edit_negatives(a: &Manifest, b: &Manifest, edits: &[MetadataEdit]) {
    // Even an incorrect internal projection does not authorize changing roles.
    let mut role = edits[0].clone();
    let name = "Inglés Full";
    role.name = Some(name.into());
    let mut m = b.clone();
    m.inventory.streams[1].ffprobe.0.get_mut("tags").unwrap()["title"] = json!(name);
    m.inventory.tracks[1]
        .mkvmerge
        .0
        .get_mut("properties")
        .unwrap()["track_name"] = json!(name);
    assert_eq!(
        validate_copy(a, &m, std::slice::from_ref(&role), None, |s| Some(
            if s.inventory.source == a.inventory.source {
                vec![role.clone()]
            } else {
                vec![]
            }
        )),
        Err(NotProven::LanguageOrRoleChanged)
    );
    let dup = [edits[0].clone(), edits[0].clone()];
    assert_eq!(
        validate_copy(a, b, &dup, None, fixture_projection),
        Err(NotProven::InvalidEdits)
    );
    assert_eq!(
        validate_copy(a, b, edits, None, |_| Some(vec![])),
        Err(NotProven::InvalidEdits)
    );
    let mut spoof = b.clone();
    spoof.inventory.tracks[1].uid = spoof.inventory.tracks[0].uid;
    assert_eq!(
        validate_copy(a, &spoof, edits, None, fixture_projection),
        Err(NotProven::InventoryBlocked)
    );
}

// Independent test oracle, not the proof API. Observe every encoded packet
// and its stream number, native timestamps/duration, flags, size and digest.
fn packet_evidence(d: &Scratch, name: &str) -> serde_json::Value {
    let json = d.run(
        "ffprobe",
        &[
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "matroska,webm",
            "-show_packets",
            "-show_streams",
            "-show_data_hash",
            "sha256",
            "-show_entries",
            "packet=stream_index,pts,dts,duration,flags,size,data_hash:stream=index,extradata_hash",
            "-of",
            "json",
            "-i",
            name,
        ],
    );
    let data: serde_json::Value = serde_json::from_str(&json).unwrap();
    let packets = data["packets"].as_array().unwrap();
    for index in 0..=2 {
        assert!(packets.iter().any(|p| {
            p["stream_index"] == index
                && p["data_hash"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("SHA256:"))
        }));
    }
    assert!(data["streams"][1]["extradata_hash"].is_string());
    // '-show_streams' may include dispositions/tags as siblings: only compare
    // the requested packet evidence and per-stream codec private data digests.
    json!({"packets": packets, "extradata": data["streams"].as_array().unwrap().iter().map(|s| (&s["index"], &s["extradata_hash"])).collect::<Vec<_>>()})
}

#[test]
#[ignore = "requires CPU-only FFmpeg and MKVToolNix on PATH"]
fn metadata_only_copy_and_independent_content_evidence() {
    let d = Scratch::new();
    subtitles_and_video(&d);
    let before = observe(&d, "source.mkv");
    let original = fs::read(d.path("source.mkv")).unwrap();
    let edits = fixture_projection(&before).unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].name.as_deref(), Some("Inglés"));
    assert_eq!(
        before.inventory.streams[0].ffprobe.0["color_transfer"],
        "smpte2084"
    );
    assert_eq!(before.inventory.streams[1].ffprobe.0["codec_name"], "ass");
    assert_eq!(
        before.inventory.streams[2].ffprobe.0["codec_name"],
        "hdmv_pgs_subtitle"
    );
    assert_eq!(
        before.inventory.streams[2].ffprobe.0["disposition"]["forced"],
        1
    );
    assert_eq!(
        before.inventory.tracks[2].mkvmerge.0["properties"]["language_ietf"],
        "es-MX"
    );
    fs::copy(d.path("source.mkv"), d.path("copy.mkv")).unwrap();
    d.run(
        "mkvpropedit",
        &[
            "--command-line-charset",
            "UTF-8",
            "copy.mkv",
            "--edit",
            &format!("track:={}", edits[0].uid.0),
            "--set",
            "name=Inglés",
        ],
    );
    let after = observe(&d, "copy.mkv");
    assert_eq!(fixture_projection(&after), Some(vec![]));
    let left = File::open(d.path("source.mkv")).unwrap();
    let right = File::open(d.path("copy.mkv")).unwrap();
    assert_eq!(
        validate_copy(
            &before,
            &after,
            &edits,
            Some((&left, &right)),
            fixture_projection
        ),
        Ok(())
    );
    assert_eq!(
        packet_evidence(&d, "source.mkv"),
        packet_evidence(&d, "copy.mkv")
    );
    metadata_negatives(&before, &after, &edits);
    edit_negatives(&before, &after, &edits);
    // Independent bytes: these changes are invisible in both metadata reports.
    let bytes = fs::read(d.path("copy.mkv")).unwrap();
    for marker in [&b"Synthetic attachment bytes"[..], &b"TEST"[..]] {
        let positions: Vec<_> = bytes
            .windows(marker.len())
            .enumerate()
            .filter_map(|(i, w)| (w == marker).then_some(i))
            .collect();
        assert_eq!(positions.len(), 1);
        let mut corrupt = bytes.clone();
        corrupt[positions[0]] ^= 1;
        fs::write(d.path("corrupt.mkv"), corrupt).unwrap();
        let broken = observe(&d, "corrupt.mkv");
        let file = File::open(d.path("corrupt.mkv")).unwrap();
        assert_eq!(
            preservation::compare(&broken, &after).state,
            apsis_engine::media::model::DiffState::NoObservedDifference
        );
        assert_eq!(
            validate_copy(
                &before,
                &broken,
                &edits,
                Some((&left, &file)),
                fixture_projection
            ),
            Err(NotProven::ContentDifference)
        );
        assert_eq!(
            validate_copy(
                &before,
                &after,
                &edits,
                Some((&left, &file)),
                fixture_projection
            ),
            Err(NotProven::SourceMismatch)
        );
    }
    link_negatives(&d, &before, &edits, &left, &right);
    assert_eq!(source(&d.path("source.mkv")), before.inventory.source);
    assert_eq!(fs::read(d.path("source.mkv")).unwrap(), original);
}

fn link_negatives(
    d: &Scratch,
    before: &Manifest,
    edits: &[MetadataEdit],
    left: &File,
    right: &File,
) {
    // Capture again *after* link-count changes: not merely a stale ctime.
    let alias = d.path("copy-alias.mkv");
    fs::hard_link(d.path("copy.mkv"), &alias).unwrap();
    let twice_linked = observe(d, "copy.mkv");
    assert_eq!(
        validate_copy(
            before,
            &twice_linked,
            edits,
            Some((left, right)),
            fixture_projection
        ),
        Err(NotProven::SourceMismatch)
    );
    fs::remove_file(alias).unwrap();
    let after = observe(d, "copy.mkv");
    // A separate sacrificial source so the original fixture stays pinned and intact.
    let disposable = d.path("unlink-negative.mkv");
    fs::copy(d.path("source.mkv"), &disposable).unwrap();
    let stand_in = File::open(&disposable).unwrap();
    let mut unlinked = observe(d, "unlink-negative.mkv");
    fs::remove_file(disposable).unwrap();
    unlinked.inventory.source = identity(&stand_in.metadata().unwrap());
    assert_eq!(
        validate_copy(
            &unlinked,
            &after,
            edits,
            Some((&stand_in, right)),
            fixture_projection
        ),
        Err(NotProven::SourceMismatch)
    );
}
