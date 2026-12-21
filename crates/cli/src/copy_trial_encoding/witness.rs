//! Sample controls, not identity substitutes: even if decoded samples and packet
//! witnesses match, a different track UID means they cannot discharge retention.
use super::*;
use serde::Deserialize;

async fn inspect(tool: PathBuf, f: &File, args: &[&str]) -> Result<Vec<u8>, Error> {
    let mut c = limited(tool)?;
    c.args(args)
        .stdin(f.try_clone().map_err(|_| Error::Internal)?);
    let bytes = probe::capture(c, Some(0)).await?.0;
    if !(1..=64 * 1024).contains(&bytes.len()) {
        return Err(Error::ProbeLimit);
    }
    Ok(bytes)
}

#[derive(Deserialize, PartialEq, Eq)]
struct Packet {
    pts: i64,
    dts: i64,
    duration: i64,
    size: String,
    flags: String,
    data_hash: String,
}
#[derive(Deserialize)]
struct Records {
    packets: Vec<Packet>,
    streams: [Clock; 1],
}
#[derive(Deserialize)]
struct Clock {
    time_base: String,
}
async fn audio(f: &File) -> Result<Vec<Packet>, Error> {
    let tool = Tool::FixtureAudio.path()?.with_file_name("ffprobe");
    let bytes = inspect(
        tool,
        f,
        &[
            "-v",
            "error",
            "-cpucount",
            "1",
            "-threads",
            "1",
            "-protocol_whitelist",
            "file",
            "-f",
            "matroska",
            "-select_streams",
            "a:0",
            "-show_packets",
            "-show_entries",
            "packet=pts,dts,duration,size,flags,data_hash:stream=time_base",
            "-show_data_hash",
            "sha256",
            "-of",
            "json",
            "/proc/self/fd/0",
        ],
    )
    .await?;
    let records: Records = serde_json::from_slice(&bytes).map_err(|_| Error::MediaMetadata)?;
    if records.streams[0].time_base != "1/1000"
        || !(2..=64).contains(&records.packets.len())
        || records.packets.iter().any(|p| {
            p.duration <= 0
                || !p.size.parse::<u32>().is_ok_and(|s| s > 0)
                || !p
                    .data_hash
                    .strip_prefix("SHA256:")
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Err(Error::MediaMetadata);
    }
    Ok(records.packets)
}

pub(super) async fn video(f: &File) -> Result<Vec<u8>, Error> {
    let bytes = inspect(
        Tool::FixtureAudio.path()?,
        f,
        &[
            "-nostdin",
            "-v",
            "error",
            "-cpucount",
            "1",
            "-filter_threads",
            "1",
            "-threads",
            "1",
            "-hwaccel",
            "none",
            "-protocol_whitelist",
            "file",
            "-f",
            "matroska",
            "-i",
            "/proc/self/fd/0",
            "-map",
            "0:v:0",
            "-fps_mode",
            "passthrough",
            "-enc_time_base:v",
            "demux",
            "-c:v",
            "rawvideo",
            "-threads:v",
            "1",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "framehash",
            "-hash",
            "sha256",
            "pipe:1",
        ],
    )
    .await?;
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::MediaMetadata)?;
    if !text.contains("#tb 0: 1/1000")
        || !text.contains("#dimensions 0: 64x64")
        || text.lines().filter(|l| !l.starts_with('#')).count() != 5
    {
        return Err(Error::MediaFailed);
    }
    Ok(bytes)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Controls {
    pub(super) same_picture_timeline: bool,
    pub(super) same_audio_packets: bool,
}
pub(super) async fn compare(a: &File, b: &File) -> Result<Controls, Error> {
    Ok(Controls {
        same_picture_timeline: video(a).await? == video(b).await?,
        same_audio_packets: audio(a).await? == audio(b).await?,
    })
}
