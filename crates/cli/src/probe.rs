use std::process::Stdio;
use std::time::Duration;

use apsis_engine::{Probe, parse_probe};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::time::{Instant, timeout_at};

use crate::Error;

const STDOUT_MAX: usize = 8 << 20;
const STDERR_MAX: usize = 64 << 10;
const TIMEOUT: Duration = Duration::from_secs(30);

async fn drain(
    mut pipe: impl AsyncRead + Unpin,
    limit: usize,
    retain: usize,
    kept: &mut Vec<u8>,
) -> Result<usize, Error> {
    let mut total = 0;
    let mut chunk = [0; 4096];
    loop {
        let n = pipe.read(&mut chunk).await.map_err(|_| Error::Internal)?;
        if n == 0 {
            return Ok(total);
        }
        total += n;
        if total > limit {
            return Err(Error::ProbeLimit);
        }
        let copy = n.min(retain.saturating_sub(kept.len()));
        kept.extend_from_slice(&chunk[..copy]);
    }
}

pub(super) async fn query(path: &str) -> Result<Probe, Error> {
    let mut command = Command::new("ffprobe");
    command
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2",
            "-enable_drefs",
            "0",
            "-use_absolute_path",
            "0",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
            "-i",
        ])
        .arg(path)
        .env_remove("FFREPORT")
        .stdin(Stdio::null());
    parse(&capture(command, None).await?.0)
}

/// `None` discards diagnostics (legacy mode). `Some(n)` accepts at most n
/// stderr bytes for inspection, never a truncated prefix. The hard pipe
/// ceilings, deadline and direct-child reap apply regardless of the mode.
pub(super) async fn capture(
    mut command: Command,
    diagnostic_max: Option<usize>,
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let deadline = Instant::now() + TIMEOUT;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Error::ProbeUnavailable)?;
    // Dropping `capture` closes both pipes on *every* path (including timeout).
    let mut buf = Vec::new();
    let mut stderr_bytes = Vec::new();
    let capture = async {
        let stdout = child.stdout.take().ok_or(Error::Internal)?;
        let stderr = child.stderr.take().ok_or(Error::Internal)?;
        let (_, diagnostics, status) = tokio::try_join!(
            drain(stdout, STDOUT_MAX, STDOUT_MAX, &mut buf),
            drain(
                stderr,
                STDERR_MAX,
                diagnostic_max.unwrap_or(0),
                &mut stderr_bytes
            ),
            async { child.wait().await.map_err(|_| Error::Internal) }
        )?;
        Ok((status, diagnostics))
    };
    match timeout_at(deadline, capture)
        .await
        .unwrap_or(Err(Error::ProbeTimeout))
    {
        Ok((status, n)) if status.success() && diagnostic_max.is_none_or(|max| n <= max) => {
            Ok((buf, stderr_bytes))
        }
        Ok(_) => Err(Error::ProbeFailed),
        Err(err) => {
            // start_kill can race normal exit. In either case wait for the direct child.
            let _ = child.start_kill();
            child.wait().await.map_err(|_| Error::Internal)?;
            Err(err)
        }
    }
}

fn parse(buf: &[u8]) -> Result<Probe, Error> {
    // parse_probe defaults a missing `streams` to []; v1 requires the array to exist.
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(rename = "streams")]
        _streams: Vec<serde::de::IgnoredAny>,
    }
    let s = std::str::from_utf8(buf).map_err(|_| Error::ProbeInvalid)?;
    if !s.trim_start().starts_with('{') {
        return Err(Error::ProbeInvalid);
    }
    serde_json::from_str::<Envelope>(s).map_err(|_| Error::ProbeInvalid)?;
    let p = parse_probe(s).map_err(|_| Error::ProbeInvalid)?;
    if !p.duration.is_finite() {
        return Err(Error::ProbeInvalid);
    }
    Ok(p)
}
