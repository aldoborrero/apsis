//! Local JSON v1 interface. Only the metadata probe starts a child process.
mod input;
#[cfg(target_os = "linux")]
mod media;
mod probe;

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use apsis_engine::{
    FileFacts, PlanOptions, PlanStatus, Probe, build_context, plan_with, resolve_effective_profile,
};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
enum Error {
    Usage,
    Input,
    Profile,
    Policy(&'static str),
    ProbeUnavailable,
    ProbeFailed,
    ProbeInvalid,
    ProbeLimit,
    ProbeTimeout,
    Override,
    Internal,
    MediaType,
    SourceChanged,
    MediaMetadata,
    MediaTool(&'static str, &'static str),
}

impl Error {
    fn public(self) -> (u8, &'static str, &'static str) {
        match self {
            Self::Usage => (
                2,
                "usage",
                "Expected inspect [--inventory-v1] [--] FILE, plan --config TOML --profile NAME [--] FILE or policy --config TOML --library ID [--] [FILE].",
            ),
            Self::Input => (
                3,
                "input",
                "Expected a readable local regular media file with a UTF-8 path.",
            ),
            Self::Policy(code) => (4, code, "Cannot resolve the selected media policy."),
            Self::Profile => (
                4,
                "profile",
                "Cannot load the selected profile or validate its rules.",
            ),
            Self::ProbeUnavailable => (5, "probe_unavailable", "Cannot start ffprobe."),
            Self::ProbeFailed => (5, "probe_failed", "ffprobe did not complete successfully."),
            Self::ProbeInvalid => (5, "probe_invalid", "Invalid ffprobe metadata."),
            Self::ProbeLimit => (5, "probe_limit", "ffprobe output exceeded its byte limit."),
            Self::ProbeTimeout => (
                5,
                "probe_timeout",
                "ffprobe exceeded its 30-second deadline.",
            ),
            Self::Override => (
                6,
                "override",
                "Profile rules could not be resolved for this input.",
            ),
            Self::MediaType => (5, "media_type", "Expected a bounded Matroska EBML header."),
            Self::SourceChanged => (
                5,
                "source_changed",
                "Media identity changed during inspection.",
            ),
            Self::MediaMetadata => (5, "media_metadata", "Invalid or disallowed media metadata."),
            Self::MediaTool(code, message) => (5, code, message),
            Self::Internal => (1, "internal", "Internal query error."),
        }
    }
}

fn inspect(input: &str, p: &Probe) -> Value {
    let video = p.video.as_ref().map(|s| {
        json!({
            "index":s.index, "codec":s.codec, "width":s.width, "height":s.height,
            "bitrate":s.bitrate, "bit_depth":s.bit_depth, "color_transfer":s.color_transfer,
        })
    });
    let audio: Vec<_> = p
        .audio
        .iter()
        .map(|s| {
            json!({
                "index":s.index, "codec":s.codec, "channels":s.channels, "language":s.language,
                "title":s.title, "is_default":s.is_default,
            })
        })
        .collect();
    let subtitles: Vec<_> = p
        .subtitles
        .iter()
        .map(|s| {
            json!({
                "index":s.index, "codec":s.codec, "language":s.language, "title":s.title,
                "is_default":s.is_default, "forced":s.forced,
            })
        })
        .collect();
    json!({"input":input, "duration":p.duration, "video":video, "audio":audio, "subtitles":subtitles})
}

async fn run(command: Option<&str>, args: impl Iterator<Item = OsString>) -> Result<Value, Error> {
    #[cfg(target_os = "linux")]
    if command == Some("policy") {
        let (policy, path) = input::policy(args)?;
        return match path {
            Some(path) => media::inspect(&path, Some(&policy)).await,
            None => Ok(json!({"mode":"policy_v1","policy":policy})),
        };
    }
    let (path, selected) = input::arguments(command, args)?;
    // Validate even rules that will not match, before starting ffprobe.
    let selected = match selected {
        #[cfg(target_os = "linux")]
        input::Mode::Inventory => return media::inspect(&path, None).await,
        #[cfg(not(target_os = "linux"))]
        input::Mode::Inventory => {
            return Err(Error::MediaTool(
                "media_unavailable",
                "This inspection mode requires Linux procfs.",
            ));
        }
        input::Mode::Plan(config, name) => Some((name.clone(), input::profile(&config, &name)?)),
        input::Mode::Inspect => None,
    };
    let (path, size) = input::media(&path)?;
    let p = probe::query(&path).await?;
    let Some((name, base)) = selected else {
        return Ok(inspect(&path, &p));
    };
    let effective = if base.rules.is_empty() {
        base
    } else {
        let ext = std::path::Path::new(&path)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let facts = FileFacts {
            path: &path,
            container: &ext,
            duration: p.duration,
            size,
        };
        let ctx = build_context(&p, &facts).map_err(|_| Error::Override)?;
        resolve_effective_profile(&base, &base.rules, &ctx).map_err(|_| Error::Override)?
    };
    let plan = plan_with(&path, &p, &effective, &PlanOptions { force: false });
    let status = match plan.status {
        PlanStatus::Unsupported => "unsupported",
        PlanStatus::Compliant => "noop",
        PlanStatus::ChangesRequired => "changes_required",
    };
    Ok(
        json!({"input":path, "profile":name, "mode":"legacy_preview", "status":status,
              "video":plan.video, "reasons":plan.reasons, "skip_reason":plan.skip_reason}),
    )
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let subcommand = args.next();
    let command = subcommand
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|s| matches!(*s, "inspect" | "plan" | "policy"));
    let (code, response) = match run(command, args).await {
        Ok(result) => (
            0,
            json!({"schema_version":1, "command":command, "ok":true, "result":result}),
        ),
        Err(err) => {
            let (exit, code, message) = err.public();
            (
                exit,
                json!({"schema_version":1, "command":command, "ok":false, "error":{"code":code, "message":message}}),
            )
        }
    };
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &response).is_err() || out.write_all(b"\n").is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::from(code)
}
