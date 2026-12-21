//! Local query protocol. No user-supplied facts, inferred library or writer.
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf, process::ExitCode};

use apsis_engine::policy::{
    self, ConfigError, ErrorCode, LibraryId,
    predicates::{AdmissionError, CompileError},
};
use serde_json::{Value, json};

use crate::{Error, input, success};

#[cfg(target_os = "linux")]
#[derive(serde::Serialize)]
struct Explained<'a> {
    status: &'static str,
    explanation: &'a policy::ExplainV1,
}

enum Observation {
    Explain,
    Plan,
}
enum Query {
    Validate,
    Media(Observation, LibraryId, PathBuf),
}

fn arguments(mut args: impl Iterator<Item = OsString>) -> Result<(PathBuf, Query), Error> {
    let observation = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("validate") => None,
        Some("explain") => Some(Observation::Explain),
        Some("plan") => Some(Observation::Plan),
        _ => return Err(Error::PolicyUsage),
    };
    let (mut config, mut library, mut media) = (None, None, None);
    while let Some(token) = args.next() {
        match token.to_str() {
            Some("--config") if config.is_none() => {
                config = Some(PathBuf::from(args.next().ok_or(Error::PolicyUsage)?));
            }
            Some("--library") if observation.is_some() && library.is_none() => {
                let id = args
                    .next()
                    .ok_or(Error::PolicyUsage)?
                    .into_string()
                    .map_err(|_| Error::PolicyUsage)?;
                library = Some(LibraryId::try_from(id).map_err(|_| Error::PolicyUsage)?);
            }
            _ if observation.is_some() => {
                let path = if token == "--" {
                    args.next().ok_or(Error::PolicyUsage)?
                } else if token.as_encoded_bytes().starts_with(b"-") {
                    return Err(Error::PolicyUsage);
                } else {
                    token
                };
                if args.next().is_some() {
                    return Err(Error::PolicyUsage);
                }
                media = Some(path.into());
                break;
            }
            _ => return Err(Error::PolicyUsage),
        }
    }
    let query = if let Some(op) = observation {
        Query::Media(
            op,
            library.ok_or(Error::PolicyUsage)?,
            media.ok_or(Error::PolicyUsage)?,
        )
    } else {
        Query::Validate
    };
    Ok((config.ok_or(Error::PolicyUsage)?, query))
}

pub(super) async fn run(args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
    let (config, query) = arguments(args)?;
    let bytes =
        input::config_bytes(&config, policy::DOCUMENT_BYTES).map_err(|_| Error::PolicyRead)?;
    let compiled = policy::compile_policy(&bytes).map_err(Error::PolicyConfig)?;
    match query {
        Query::Validate => {
            let libraries: BTreeMap<_, _> = compiled
                .libraries()
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            Ok(success(
                Some("policy"),
                &json!({"status":"valid", "policy_version":1, "revision":compiled.revision(), "libraries":libraries}),
            ))
        }
        Query::Media(op, library, path) => {
            compiled
                .resolve(&library)
                .map_err(|_| Error::UnknownLibrary)?;
            #[cfg(target_os = "linux")]
            {
                if matches!(op, Observation::Plan) {
                    let plan = crate::media::observe_policy(&path, |mkv, ff, obs| {
                        compiled
                            .plan_observation(&library, mkv, ff, obs)
                            .map_err(|_| Error::UnknownLibrary)
                    })
                    .await?;
                    return Ok(success(Some("policy"), plan.report()));
                }
                let evaluation = crate::media::observe_policy(&path, |mkv, ff, obs| {
                    compiled
                        .evaluate_observation(&library, mkv, ff, obs)
                        .map_err(|_| Error::UnknownLibrary)
                })
                .await?;
                let explanation = policy::explain(&evaluation);
                // The engine keeps local reviews on an advisory. Expose that
                // distinction without reinterpreting a row or serializing intents.
                let status = if explanation.blocker.is_some() {
                    "blocked"
                } else if !explanation.reviews.is_empty() {
                    "review"
                } else {
                    "advisory"
                };
                Ok(success(
                    Some("policy"),
                    &Explained {
                        status,
                        explanation,
                    },
                ))
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (path, op);
                Err(Error::MediaTool(
                    "media_unavailable",
                    "This query requires Linux procfs.",
                ))
            }
        }
    }
}

// Closed wire vocabulary: never Debug/Display a parser, CEL program or its input.
pub(super) fn diagnostic(error: &ConfigError) -> Value {
    match error {
        ConfigError::Structure(e) => {
            let code = match e.code {
                ErrorCode::InvalidDocument => "invalid_document",
                ErrorCode::UnsupportedVersion => "unsupported_version",
                ErrorCode::LimitExceeded => "limit_exceeded",
                ErrorCode::UnknownReference => "unknown_reference",
                ErrorCode::ScopeMismatch => "scope_mismatch",
                ErrorCode::Cycle => "cycle",
                ErrorCode::Duplicate => "duplicate",
                ErrorCode::InvalidKey => "invalid_key",
                ErrorCode::InvalidLabel => "invalid_label",
                ErrorCode::ReviewConflict => "review_conflict",
            };
            json!({"code":code,"location":e.location})
        }
        ConfigError::Predicate(CompileError::Predicate { rule, cause }) => {
            let location = format!("rules.{}.when", rule.as_str());
            match cause {
                AdmissionError::UnsupportedPredicate => {
                    json!({"code":"unsupported_predicate", "location":location})
                }
                AdmissionError::LimitExceeded(limit) => {
                    json!({"code":"limit_exceeded", "location":location, "limit":limit})
                }
            }
        }
        ConfigError::Predicate(CompileError::RuleConflict {
            profile,
            first,
            second,
        }) => {
            json!({"code":"rule_conflict", "location":format!("profiles.{}.rules", profile.as_str()), "rules":[first.as_str(), second.as_str()]})
        }
    }
}
