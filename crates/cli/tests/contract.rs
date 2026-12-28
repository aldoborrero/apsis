#[test]
fn json_v1() {
    // Black-box suite runs the actual Cargo binary with a private PATH per invocation.
    let status = std::process::Command::new("python3")
        .args(["-I", "tests/contract.py", env!("CARGO_BIN_EXE_apsis")])
        .status()
        .expect("CLI contract tests require python3, ffmpeg, ffprobe and mkvmerge on PATH");
    assert!(status.success(), "JSON v1 contract suite failed: {status}");
}
