//! Command handlers for `tikz ...`.
//!
//! Three commands, in the order a user meets them: `tikz install` downloads the
//! pinned engine and CJK font and primes the offline bundle (the only step that
//! uses the network), `tikz status` reports what is installed without starting
//! anything, and `tikz render` typesets one figure body into an SVG inside the
//! workspace. Every command prints exactly one JSON object with `--json` and
//! keeps its human messages on stderr.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;

use crate::cli::{Outcome, confirm, data_outcome, error_outcome, format_bytes};
use crate::error::Error;
use crate::fetch::HttpPolicy;
use crate::root::Root;
use crate::tikz::{self, RenderRequest};
use crate::tool::Consent;

pub(crate) fn render(
    workspace: Option<PathBuf>,
    source: PathBuf,
    output: Option<PathBuf>,
    force: bool,
    allow_redirected: bool,
    timeout: u64,
) -> Outcome {
    let request = RenderRequest {
        workspace: workspace.unwrap_or_else(|| PathBuf::from(".")),
        source,
        output,
        force,
        allow_redirected,
        timeout: Duration::from_secs(timeout),
    };
    let mut progress = |line: &str| eprintln!("{line}");
    match tikz::render(&request, &mut progress) {
        Ok(report) => {
            let mut human = vec![format!(
                "reinforce-kit tikz render: {} -> {} ({} SVG, {} ms, isolation {}){}",
                report.source,
                report.output,
                format_bytes(report.svg_bytes),
                report.duration_ms,
                report.isolation.as_str(),
                if report.cached {
                    ", from the cache"
                } else {
                    ""
                }
            )];
            if report.ink_colours > 0 {
                human.push(format!(
                    "{} black fill or stroke value(s) now inherit the page colour",
                    report.ink_colours
                ));
            }
            human.extend(report.warnings.iter().cloned());
            data_outcome("tikz render", json!(report), human)
        }
        Err(error) => error_outcome("tikz render", error),
    }
}

pub(crate) fn install(yes: bool) -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("tikz install", error),
    };
    let details = match tikz::install_details() {
        Ok(details) => details,
        Err(error) => return error_outcome("tikz install", error),
    };
    let status = tikz::status(&root);
    if status.ready {
        return data_outcome(
            "tikz install",
            json!({
                "ready": true,
                "already_installed": true,
                "engine": status.engine,
                "engine_version": status.engine_version,
                "font": status.font,
                "primed_at": status.primed_at,
            }),
            vec![format!(
                "reinforce-kit tikz install: TikZ rendering is already installed and verified in {}; nothing downloaded",
                root.path.display()
            )],
        );
    }
    let consent = match confirm(yes, &details) {
        Ok(consent) => consent,
        Err(error) => return error_outcome("tikz install", error),
    };
    if consent != Consent::Granted {
        return error_outcome(
            "tikz install",
            Error::Usage("the install was not confirmed; nothing was downloaded".to_owned()),
        );
    }
    let mut progress = |line: &str| eprintln!("{line}");
    // The engine download is the narrow tool policy; the font comes from the
    // same pinned-hash mechanism through the asset policy.
    match tikz::install(
        &root,
        Consent::Granted,
        &HttpPolicy::for_assets(),
        &mut progress,
    ) {
        Ok(outcome) => {
            let mut human = details;
            human.push(format!(
                "reinforce-kit tikz install: tectonic {} ({}) {}; {} {}",
                outcome.engine_version,
                outcome.engine_target,
                if outcome.engine_already_installed {
                    "was already installed".to_owned()
                } else {
                    format!(
                        "installed, {} downloaded",
                        format_bytes(outcome.downloaded_bytes)
                    )
                },
                outcome.font,
                if outcome.font_already_installed {
                    "was already installed".to_owned()
                } else {
                    "downloaded".to_owned()
                }
            ));
            human.push(format!(
                "primed the offline bundle: {} file(s), {}; verified with --only-cached inside isolation `{}`",
                outcome.bundle_files,
                format_bytes(outcome.bundle_bytes),
                outcome.isolation.as_str()
            ));
            data_outcome("tikz install", json!(outcome), human)
        }
        Err(error) => error_outcome("tikz install", error),
    }
}

pub(crate) fn status() -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("tikz status", error),
    };
    let status = tikz::status(&root);
    let mut human = vec![format!(
        "reinforce-kit tikz status: {} {} is {}; the {} font is {}; the offline bundle holds {} file(s), {}; {} cached figure(s), {}",
        status.engine,
        status.engine_version,
        if status.engine_verified {
            "installed and verified"
        } else if status.engine_installed {
            "installed but not verified"
        } else {
            "not installed"
        },
        status.font,
        if status.font_installed {
            "installed"
        } else {
            "missing"
        },
        status.bundle_files,
        format_bytes(status.bundle_bytes),
        status.cache_entries,
        format_bytes(status.cache_bytes)
    )];
    human.extend(
        status
            .problems
            .iter()
            .map(|problem| format!("problem: {problem}")),
    );
    let ready = status.ready;
    let mut outcome = data_outcome("tikz status", json!(status), human);
    if !ready {
        outcome.exit = 1;
        if let serde_json::Value::Object(map) = &mut outcome.json {
            map.insert("ok".to_owned(), serde_json::Value::Bool(false));
        }
    }
    outcome
}
