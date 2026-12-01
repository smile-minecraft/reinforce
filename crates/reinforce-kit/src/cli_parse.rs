//! Command handlers for `engine ...` and `parse`.
//!
//! `engine install` prints every source, size and licence before asking for
//! consent; nothing is downloaded before the confirmation. `parse` is always
//! offline, writes one JSON object with `--json`, and records how strongly the
//! engine was isolated in the document itself.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::json;

use crate::cli::{EngineCommand, Outcome, confirm, data_outcome, error_outcome, format_bytes};
use crate::engine::{self, InstallPlan};
use crate::error::Error;
use crate::fetch::HttpPolicy;
use crate::parse::{self, ParseReport, ParseRequest};
use crate::report::Diagnostic;
use crate::root::Root;
use crate::tool::Consent;

pub(crate) fn engine_command(command: EngineCommand) -> Outcome {
    match command {
        EngineCommand::List => engine_list(),
        EngineCommand::Install { name, yes } => engine_install(&name, yes),
        EngineCommand::Verify { name } => engine_verify(&name),
        EngineCommand::Remove { name, yes } => engine_remove(&name, yes),
    }
}

fn engine_list() -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("engine list", error),
    };
    let states = engine::list(&root);
    let mut human = Vec::new();
    for state in &states {
        let descriptor = &state.descriptor;
        let status = if state.ready {
            "ready".to_owned()
        } else if state.installed {
            "installed but not verified".to_owned()
        } else {
            "not installed".to_owned()
        };
        human.push(format!(
            "{} {}: {status} ({}; license {})",
            descriptor.name, descriptor.version, descriptor.summary, descriptor.license
        ));
        human.push(format!(
            "  source: {} (license {})",
            descriptor.homepage, descriptor.license_url
        ));
        if let Some(license) = descriptor.model_license {
            human.push(format!(
                "  models: {} ({}, {})",
                descriptor.model_license_url.unwrap_or(descriptor.homepage),
                license,
                format_bytes(descriptor.model_bytes)
            ));
        }
        if descriptor.builtin {
            human.push("  built in; nothing to download".to_owned());
        } else if !state.ready {
            human.push(format!(
                "  install with `reinforce-kit engine install {} --yes`",
                descriptor.name
            ));
        }
        for problem in &state.problems {
            human.push(format!("  problem: {problem}"));
        }
        for note in &state.notes {
            human.push(format!("  note: {note}"));
        }
    }
    match serde_json::to_value(&states) {
        Ok(value) => data_outcome("engine list", json!({ "engines": value }), human),
        Err(error) => error_outcome(
            "engine list",
            Error::Environment(format!("cannot serialize the engine list: {error}")),
        ),
    }
}

fn engine_install(name: &str, yes: bool) -> Outcome {
    let Some(descriptor) = engine::descriptor(name) else {
        return error_outcome("engine install", Error::Usage(unknown_engine(name)));
    };
    let Some(engine) = engine::find(name) else {
        return error_outcome("engine install", Error::Usage(unknown_engine(name)));
    };
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("engine install", error),
    };
    let existing = engine.probe(&root);
    if existing.ready {
        return data_outcome(
            "engine install",
            json!({
                "engine": descriptor.name,
                "version": descriptor.version,
                "installed": true,
                "already_installed": true,
                "steps": [],
            }),
            vec![format!(
                "reinforce-kit engine install: {} {} is already installed and verified; nothing downloaded",
                descriptor.name, descriptor.version
            )],
        );
    }
    let plan = match engine.install_plan(&root) {
        Ok(plan) => plan,
        Err(error) => return error_outcome("engine install", error),
    };
    let details = install_details(&plan);
    let consent = match confirm(yes, &details) {
        Ok(consent) => consent,
        Err(error) => return error_outcome("engine install", error),
    };
    if consent != Consent::Granted {
        return error_outcome(
            "engine install",
            Error::Usage("the install was not confirmed; nothing was downloaded".to_owned()),
        );
    }
    let mut progress = |line: &str| eprintln!("{line}");
    let outcomes = match engine::execute(&root, &plan, &HttpPolicy::for_models(), &mut progress) {
        Ok(outcomes) => outcomes,
        Err(error) => return error_outcome("engine install", error),
    };
    let mut verification = engine.verify(&root);
    verification.problems.extend(engine.health(&root));
    verification.ready = verification.problems.is_empty();
    let mut human = details;
    for outcome in &outcomes {
        human.push(format!("  {}: {}", outcome.label, outcome.detail));
    }
    if verification.ready {
        human.push(format!(
            "reinforce-kit engine install: {} {} is installed and verified",
            descriptor.name, descriptor.version
        ));
    } else {
        human.push(format!(
            "reinforce-kit engine install: {} {} was installed but verification failed",
            descriptor.name, descriptor.version
        ));
        for problem in &verification.problems {
            human.push(format!("  problem: {problem}"));
        }
    }
    let json = json!({
        "command": "engine install",
        "ok": verification.ready,
        "engine": descriptor.name,
        "version": descriptor.version,
        "installed": true,
        "already_installed": false,
        "steps": outcomes,
        "ready": verification.ready,
        "problems": verification.problems,
    });
    Outcome {
        exit: if verification.ready { 0 } else { 1 },
        json,
        human,
    }
}

fn engine_verify(name: &str) -> Outcome {
    let Some(descriptor) = engine::descriptor(name) else {
        return error_outcome("engine verify", Error::Usage(unknown_engine(name)));
    };
    let Some(engine) = engine::find(name) else {
        return error_outcome("engine verify", Error::Usage(unknown_engine(name)));
    };
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("engine verify", error),
    };
    let mut probe = engine.verify(&root);
    probe.problems.extend(engine.health(&root));
    probe.ready = probe.problems.is_empty();
    let mut human = Vec::new();
    if probe.ready {
        human.push(format!(
            "reinforce-kit engine verify: {} {} is installed and every recorded file matches",
            descriptor.name, descriptor.version
        ));
    } else {
        human.push(format!(
            "reinforce-kit engine verify: {} {} failed verification",
            descriptor.name, descriptor.version
        ));
        for problem in &probe.problems {
            human.push(format!("  problem: {problem}"));
        }
    }
    for note in &probe.notes {
        human.push(format!("  note: {note}"));
    }
    let json = json!({
        "command": "engine verify",
        "ok": probe.ready,
        "engine": descriptor.name,
        "version": descriptor.version,
        "installed": probe.installed,
        "ready": probe.ready,
        "problems": probe.problems,
        "notes": probe.notes,
    });
    Outcome {
        exit: if probe.ready { 0 } else { 1 },
        json,
        human,
    }
}

fn engine_remove(name: &str, yes: bool) -> Outcome {
    let Some(descriptor) = engine::descriptor(name) else {
        return error_outcome("engine remove", Error::Usage(unknown_engine(name)));
    };
    if descriptor.builtin {
        return error_outcome(
            "engine remove",
            Error::Usage(format!(
                "`{name}` is built into reinforce-kit; there is nothing to remove"
            )),
        );
    }
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("engine remove", error),
    };
    let mut paths = Vec::new();
    let mut bytes = 0u64;
    let environment = engine::environment_dir(&root, name);
    if environment.exists() {
        if let Ok(usage) = crate::root::measure_directory(&environment) {
            bytes += usage.bytes;
        }
        paths.push(environment);
    }
    if let Some(directory) = descriptor.model_dir {
        let models = root.path.join(directory);
        if models.exists() {
            if let Ok(usage) = crate::root::measure_directory(&models) {
                bytes += usage.bytes;
            }
            paths.push(models);
        }
    }
    let mut details = vec![format!(
        "removing engine {} {} and everything it installed:",
        descriptor.name, descriptor.version
    )];
    for path in &paths {
        details.push(format!("  {}", path.display()));
    }
    details.push(format!("  total: {}", format_bytes(bytes)));
    if paths.is_empty() {
        return data_outcome(
            "engine remove",
            json!({ "engine": descriptor.name, "removed": [] }),
            vec![format!(
                "reinforce-kit engine remove: {} is not installed; nothing was removed",
                descriptor.name
            )],
        );
    }
    let consent = match confirm(yes, &details) {
        Ok(consent) => consent,
        Err(error) => return error_outcome("engine remove", error),
    };
    if consent != Consent::Granted {
        return error_outcome(
            "engine remove",
            Error::Usage("the removal was not confirmed; nothing was removed".to_owned()),
        );
    }
    match engine::remove(&root, name) {
        Ok(removed) => {
            let mut human = details;
            human.push(format!(
                "reinforce-kit engine remove: removed {} director(ies), {} freed",
                removed.len(),
                format_bytes(bytes)
            ));
            data_outcome(
                "engine remove",
                json!({
                    "engine": descriptor.name,
                    "removed": removed
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>(),
                    "bytes": bytes,
                }),
                human,
            )
        }
        Err(error) => error_outcome("engine remove", error),
    }
}

fn unknown_engine(name: &str) -> String {
    format!(
        "unknown engine `{name}`; engines in this build: {}. docling, marker, paddleocr-vl and glm-ocr are listed by doctor but are not implemented yet",
        engine::NAMES.join(", ")
    )
}

/// Everything a user is shown before an install: sources, sizes and licences.
fn install_details(plan: &InstallPlan) -> Vec<String> {
    let mut lines = vec![format!(
        "installing engine {} {}:",
        plan.engine, plan.version
    )];
    for step in &plan.steps {
        match step {
            engine::InstallStep::Tool { name } => {
                if let Some(tool) = crate::tool::find(name) {
                    lines.push(format!(
                        "  pinned tool {} {} from {} ({}, license {})",
                        tool.name,
                        tool.version,
                        tool.releases,
                        format_bytes(
                            crate::tool::platform_source(tool)
                                .map(|source| source.size)
                                .unwrap_or(0)
                        ),
                        tool.license
                    ));
                }
            }
            engine::InstallStep::Environment {
                name,
                python,
                lock,
                packages,
            } => lines.push(format!(
                "  Python {python} + {packages} package(s) for engines/{name} from PyPI ({lock}, wheel-only, --require-hashes)"
            )),
            engine::InstallStep::Download(download) => lines.push(format!(
                "  {} ({}): {} [{}]",
                download.label,
                format_bytes(download.size),
                download.url,
                download.license
            )),
        }
    }
    lines.push(format!(
        "  pinned downloads: {}",
        format_bytes(plan.download_bytes)
    ));
    for note in &plan.notes {
        lines.push(format!("  note: {note}"));
    }
    lines
}

pub(crate) fn parse_command(
    workspace: Option<PathBuf>,
    source: PathBuf,
    engine_name: Option<String>,
    ocr_mode: Option<String>,
    chunk_pages: u32,
    force: bool,
    allow_redirected: bool,
) -> Outcome {
    let workspace = workspace.unwrap_or_else(|| PathBuf::from("."));
    let engine_name = engine_name.unwrap_or_else(|| "mineru".to_owned());
    let Some(engine) = engine::find(&engine_name) else {
        return error_outcome("parse", Error::Usage(unknown_engine(&engine_name)));
    };
    let mut parameters: BTreeMap<String, String> = engine.default_parameters();
    match (&ocr_mode, parameters.contains_key("ocr_mode")) {
        (Some(mode), true) => {
            parameters.insert("ocr_mode".to_owned(), mode.clone());
        }
        (Some(_), false) => {
            return error_outcome(
                "parse",
                Error::Usage(format!(
                    "--ocr-mode only applies to engines that run OCR; `{engine_name}` accepts no parameters"
                )),
            );
        }
        (None, _) => {}
    }
    let request = ParseRequest {
        workspace,
        source,
        engine: engine_name,
        parameters,
        chunk_pages,
        force,
        allow_redirected,
    };
    let mut progress = |line: &str| eprintln!("{line}");
    match parse::parse(&request, &mut progress) {
        Ok(report) => parse_outcome(report),
        Err(error) => error_outcome("parse", error),
    }
}

fn parse_outcome(report: ParseReport) -> Outcome {
    let ok = report.ok();
    let mut human = vec![format!(
        "reinforce-kit parse: {} ({} page(s)) with {} {}: {} chunk(s), {} parsed, {} cached, {} image(s), isolation {}, {}",
        report.source,
        report.page_count,
        report.engine,
        report.engine_version,
        report.chunks,
        report.parsed_chunks,
        report.cached_chunks,
        report.images,
        report.isolation.as_str(),
        crate::document::describe_duration(std::time::Duration::from_millis(report.duration_ms))
    )];
    if ok {
        human.push(format!("wrote {}", report.output));
    }
    if !report.needs_ocr_pages.is_empty() {
        human.push(format!(
            "{} page(s) have no text layer and need OCR: {}",
            report.needs_ocr_pages.len(),
            summarize_pages(&report.needs_ocr_pages)
        ));
    }
    if !ok {
        human.push(
            "no page produced text; the document is recorded but every page still needs OCR. Parse the source with an OCR engine: `--engine mineru`, `--engine docling` or `--engine marker`"
                .to_owned(),
        );
    }
    let errors: Vec<Diagnostic> = if ok {
        Vec::new()
    } else {
        vec![Diagnostic::error(
            Some(report.source.clone()),
            "",
            "no page has a text layer; every page needs OCR",
        )]
    };
    let json = json!({
        "command": "parse",
        "ok": ok,
        "source": report.source,
        "sha256": report.sha256,
        "engine": report.engine,
        "engine_version": report.engine_version,
        "parameters": report.parameters,
        "page_count": report.page_count,
        "chunks": report.chunks,
        "parsed_chunks": report.parsed_chunks,
        "cached_chunks": report.cached_chunks,
        "needs_ocr_pages": report.needs_ocr_pages,
        "output": report.output,
        "images": report.images,
        "isolation": report.isolation,
        "duration_ms": report.duration_ms,
        "errors": errors,
    });
    Outcome {
        exit: if ok { 0 } else { 1 },
        json,
        human,
    }
}

fn summarize_pages(pages: &[u32]) -> String {
    let mut parts = Vec::new();
    let mut start = pages[0];
    let mut previous = pages[0];
    for page in &pages[1..] {
        if *page == previous + 1 {
            previous = *page;
            continue;
        }
        parts.push(range_label(start, previous));
        start = *page;
        previous = *page;
    }
    parts.push(range_label(start, previous));
    parts.join(", ")
}

fn range_label(first: u32, last: u32) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}-{last}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_lists_are_summarized() {
        assert_eq!(summarize_pages(&[1]), "1");
        assert_eq!(summarize_pages(&[1, 2, 3, 7, 9, 10]), "1-3, 7, 9-10");
    }

    #[test]
    fn the_install_details_name_every_source_and_licence() {
        let plan = InstallPlan {
            engine: "mineru".to_owned(),
            version: "4.0.10".to_owned(),
            steps: vec![
                engine::InstallStep::Tool { name: "uv" },
                engine::InstallStep::Download(engine::DownloadStep {
                    label: "model x".to_owned(),
                    url: "https://huggingface.co/a/b".to_owned(),
                    sha256: "00".to_owned(),
                    size: 10,
                    destination: "models/x".to_owned(),
                    license: "Apache-2.0".to_owned(),
                }),
            ],
            download_bytes: 10,
            notes: vec!["a note".to_owned()],
        };
        let details = install_details(&plan).join("\n");
        assert!(details.contains("https://huggingface.co/a/b"), "{details}");
        assert!(details.contains("Apache-2.0"), "{details}");
        assert!(details.contains("MIT OR Apache-2.0"), "{details}");
        assert!(details.contains("a note"), "{details}");
    }
}
