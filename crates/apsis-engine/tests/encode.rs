//! Exercise the generated commands against real CPU encoders when available.
use std::path::Path;
use std::process::{Command, Output};

use apsis_engine::{Backend, CpuBackend, Probe, Profile, VideoAction, parse_probe, plan};

fn execute(args: &[String]) -> Output {
    Command::new(&args[0]).args(&args[1..]).output().unwrap()
}

fn run(args: &[String]) -> Vec<u8> {
    let out = execute(args);
    assert!(
        out.status.success(),
        "{args:?}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn probe(path: &Path) -> Probe {
    let out = run(&[
        "ffprobe".into(),
        "-v".into(),
        "quiet".into(),
        "-show_streams".into(),
        "-show_format".into(),
        "-of".into(),
        "json".into(),
        path.to_str().unwrap().into(),
    ]);
    parse_probe(std::str::from_utf8(&out).unwrap()).unwrap()
}

#[test]
fn cpu_codecs_bit_depth_and_hdr_tonemap() {
    if Command::new("ffmpeg").arg("-version").output().is_err()
        || Command::new("ffprobe").arg("-version").output().is_err()
    {
        eprintln!("skipping: ffmpeg/ffprobe unavailable");
        return;
    }
    let dir = std::env::temp_dir().join(format!("apsis-encode-{}", std::process::id()));
    // Fail on a pre-existing directory; never reuse (or delete) someone else's fixtures.
    std::fs::create_dir(&dir).unwrap();
    let src = dir.join("hdr.mkv");
    run(&[
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=128x128:rate=2",
        "-frames:v",
        "2",
        "-c:v",
        "ffv1",
        "-pix_fmt",
        "yuv420p10le",
        "-vf",
        "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
        src.to_str().unwrap(),
    ]
    .map(String::from));
    let input_probe = probe(&src);
    assert!(input_probe.is_hdr());
    #[cfg(feature = "probe-exec")]
    assert_eq!(
        apsis_engine::probe::probe_file(&src, Path::new("ffprobe")).unwrap(),
        input_probe
    );
    for codec in ["hevc", "av1"] {
        for depth in [8, 10] {
            let profile: Profile = serde_json::from_value(serde_json::json!({
                "video": {"codec": codec, "bit_depth": depth, "hdr_policy": "tonemap", "skip_codecs": ["ffv1"]},
                "audio": {}, "subtitles": {}, "output": {"replace_original": false}
            })).unwrap();
            let mut file_plan = plan(src.to_str().unwrap(), &input_probe, &profile);
            assert_eq!(
                file_plan.video.action,
                VideoAction::Encode,
                "tone mapping overrides codec copy"
            );
            assert!(!file_plan.should_skip);
            assert_eq!(
                file_plan.output.output_path,
                dir.join("hdr.apsis-output.mkv").to_str().unwrap()
            );
            let backend = CpuBackend {
                ffmpeg_path: "ffmpeg".into(),
            };
            if codec == "hevc" && depth == 8 {
                // The sibling is a proposed output, not a reserved temporary file.
                let sibling = &file_plan.output.output_path;
                std::fs::write(sibling, b"existing sibling").unwrap();
                let collision = execute(&backend.build(&file_plan, &profile).unwrap().build());
                // Some ffmpeg releases exit zero on -n; verify the file itself.
                assert!(String::from_utf8_lossy(&collision.stderr).contains("already exists"));
                assert_eq!(std::fs::read(sibling).unwrap(), b"existing sibling");
            }
            let output = dir.join(format!("{codec}-{depth}.mkv"));
            file_plan.output.output_path = output.to_str().unwrap().into();
            run(&backend.build(&file_plan, &profile).unwrap().build());
            let result = probe(&output);
            assert!(!result.is_hdr());
            let video = result.video.unwrap();
            assert_eq!(video.codec, codec);
            assert_eq!(video.bit_depth, depth);
            assert_eq!(video.color_transfer, "bt709");
            assert_eq!(video.color_primaries, "bt709");
            assert_eq!(video.color_space, "bt709");
            eprintln!("verified CPU {codec} {depth}-bit BT.709");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsupported_bit_depth_is_rejected() {
    let result = serde_json::from_value::<Profile>(serde_json::json!({
        "video": {"codec": "hevc", "bit_depth": 12},
        "audio": {}, "subtitles": {}, "output": {}
    }));
    assert!(result.unwrap_err().to_string().contains("must be 8 or 10"));
}
