//! Direct-child supervision only for the test-only joint editor. Its protocol
//! accepts no bytes on either pipe. Dropping this future is *not* a cancel ack.
use std::{fs::File, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::{Instant, timeout_at},
};

use crate::Error;

pub(super) enum Exit {
    Edited(File),
    Cancelled,
}

pub(super) enum Completion {
    Reaped,
    CancelledAndReaped,
}

async fn silent(mut pipe: impl AsyncRead + Unpin, unexpected: Error) -> Result<(), Error> {
    match pipe.read(&mut [0]).await {
        Ok(0) => Ok(()),
        Ok(_) => Err(unexpected),
        Err(_) => Err(Error::Internal),
    }
}

pub(super) async fn run<F: Future<Output = ()>>(
    mut command: Command,
    cancel: impl FnOnce(u32) -> F,
) -> Result<Completion, Error> {
    // Reserve cleanup time *within* the existing 30 s ceiling.
    let end = Instant::now() + Duration::from_secs(30);
    let reap_budget = Duration::from_secs(2);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Error::ProbeUnavailable)?;
    drop(command); // no extra copy of the stdin descriptor
    let signal = cancel(child.id().ok_or(Error::Internal)?);
    let wait = async {
        let stdout = child.stdout.take().ok_or(Error::Internal)?;
        let stderr = child.stderr.take().ok_or(Error::Internal)?;
        let ((), (), status) = tokio::try_join!(
            silent(stdout, Error::MediaFailed),
            silent(stderr, Error::ProbeFailed),
            async { child.wait().await.map_err(|_| Error::Internal) }
        )?;
        if !status.success() {
            return Err(Error::ProbeFailed);
        }
        Ok(Completion::Reaped)
    };
    let result = tokio::select! {
        biased;
        () = signal => None,
        r = timeout_at(end - reap_budget, wait) => Some(r.unwrap_or(Err(Error::ProbeTimeout))),
    };
    if let Some(Ok(done)) = result {
        return Ok(done);
    }
    // Only the child we own. start_kill can race exit; neither its return nor
    // EOF on either pipe proves termination. No successful ack on wait error.
    let _ = child.start_kill();
    timeout_at(end.min(Instant::now() + reap_budget), child.wait())
        .await
        .map_err(|_| Error::ProbeTimeout)?
        .map_err(|_| Error::Internal)?;
    result.unwrap_or(Ok(Completion::CancelledAndReaped))
}
