//! Command-line surface.
//!
//! `--json` promises exactly one JSON object on stdout and nothing else; every
//! human message goes to stderr. Exit codes follow the toolkit contract:
//! 0 success, 1 a check or validation failure, 2 usage error, 3 environment,
//! IO or network error, 4 remote conflict (not used in this phase).

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{Map, Value, json};

use crate::check;
use crate::config::{self, Config};
use crate::doctor;
use crate::error::Error;
use crate::gc;
use crate::manifest::Workspace;
use crate::report::{CheckReport, Diagnostic};
use crate::root::{FilesystemReport, Root};

#[derive(Debug, Parser)]
#[command(
    name = "reinforce-kit",
    version,
    about = "Offline toolkit for Reinforce workspaces, isolated roots and machine checks"
)]
struct Cli {
    /// Print one JSON object on stdout and human messages on stderr.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a workspace layout; existing files are never overwritten.
    Init {
        /// Workspace directory (default: current directory).
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Default subject for entities that omit one.
        #[arg(long)]
        subject: Option<String>,
    },
    /// Validate a workspace, or an existing bundle with --bundle.
    Check {
        /// Workspace directory (default: current directory).
        path: Option<PathBuf>,
        /// Validate an existing bundle directory or bundle.jsonl instead.
        #[arg(long)]
        bundle: Option<PathBuf>,
    },
    /// Validate a workspace and write a bundle directory.
    Build {
        /// Workspace directory (default: current directory).
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Destination directory; must be new or empty.
        #[arg(long)]
        out: PathBuf,
    },
    /// Manage the isolated root that holds engines, models and data.
    Root {
        #[command(subcommand)]
        command: RootCommand,
    },
    /// Empty cache/ and tmp/ inside the root; a dry run unless --yes is given.
    Gc {
        /// Delete instead of only listing what would be deleted.
        #[arg(long)]
        yes: bool,
    },
    /// Report this machine and the engines it could use.
    Doctor {
        /// Read facts from a JSON file instead of probing this machine.
        #[arg(long, value_name = "FILE")]
        facts: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum RootCommand {
    /// Create a root directory and make it active.
    Init {
        /// New or empty directory, possibly on an external drive.
        path: PathBuf,
        /// Switch the active root when another one is configured.
        #[arg(long)]
        replace: bool,
    },
    /// Validate a root directory and make it active.
    Use {
        /// Existing root directory with a reinforce-root.toml.
        path: PathBuf,
    },
    /// Show the active root: usage, free space and filesystem capabilities.
    Show,
    /// Same as `show`.
    Status,
}

struct Outcome {
    exit: i32,
    json: Value,
    human: Vec<String>,
}

pub fn run() -> i32 {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            return code;
        }
    };
    let outcome = match cli.command {
        Command::Init { path, subject } => init(path, subject),
        Command::Check { path, bundle } => check_command(path, bundle),
        Command::Build { path, out } => build(path, out),
        Command::Root { command } => root_command(command),
        Command::Gc { yes } => gc_command(yes),
        Command::Doctor { facts } => doctor_command(facts),
    };
    if cli.json {
        println!(
            "{}",
            serde_json::to_string(&outcome.json).expect("a JSON value is always serializable")
        );
    } else {
        for line in &outcome.human {
            eprintln!("{line}");
        }
    }
    outcome.exit
}

fn init(path: PathBuf, subject: Option<String>) -> Outcome {
    match Workspace::init(&path, subject) {
        Ok((workspace, created)) => {
            let message = if created {
                format!(
                    "reinforce-kit init: created workspace at {}",
                    workspace.root.display()
                )
            } else {
                format!(
                    "reinforce-kit init: workspace already initialized at {}; left unchanged",
                    workspace.root.display()
                )
            };
            Outcome {
                exit: 0,
                json: json!({
                    "command": "init",
                    "ok": true,
                    "workspace": workspace.root.display().to_string(),
                    "created": created,
                }),
                human: vec![message],
            }
        }
        Err(error) => error_outcome("init", error),
    }
}

fn check_command(path: Option<PathBuf>, bundle: Option<PathBuf>) -> Outcome {
    if path.is_some() && bundle.is_some() {
        return error_outcome(
            "check",
            Error::Usage("pass either a workspace path or --bundle, not both".to_owned()),
        );
    }
    if let Some(bundle) = bundle {
        return match check::check_bundle(&bundle) {
            Ok(report) => {
                let extra = json!({
                    "source": "bundle",
                    "path": bundle.display().to_string(),
                });
                report_outcome("check", &report, extra)
            }
            Err(error) => error_outcome("check", error),
        };
    }
    let path = path.unwrap_or_else(|| PathBuf::from("."));
    match Workspace::open(&path).and_then(|workspace| check::check_workspace(&workspace)) {
        Ok(checked) => report_outcome(
            "check",
            &checked.report,
            json!({
                "source": "workspace",
                "workspace": checked.root.display().to_string(),
            }),
        ),
        Err(error) => error_outcome("check", error),
    }
}

fn build(path: PathBuf, out: PathBuf) -> Outcome {
    let opened = Workspace::open(&path);
    let workspace = match opened {
        Ok(workspace) => workspace,
        Err(error) => return error_outcome("build", error),
    };
    let checked = match check::check_workspace(&workspace) {
        Ok(checked) => checked,
        Err(error) => return error_outcome("build", error),
    };
    let extra = json!({ "out": out.display().to_string() });
    if !checked.report.is_ok() {
        return report_outcome("build", &checked.report, extra);
    }
    let Some(compiled) = checked.compiled else {
        return report_outcome("build", &checked.report, extra);
    };
    if compiled.operations.is_empty() {
        let mut report = checked.report;
        report.errors.push(Diagnostic::error(
            None,
            "content",
            "workspace has no entities to build",
        ));
        return report_outcome("build", &report, extra);
    }
    let out_dir = match crate::bundle::prepare_out_dir(&workspace.root, &out) {
        Ok(directory) => directory,
        Err(error) => return error_outcome("build", error),
    };
    match crate::bundle::write_bundle(&out_dir, &compiled) {
        Ok(written) => {
            let mut human = vec![format!(
                "reinforce-kit build: wrote {} operation(s) and {} asset(s) to {}",
                written.operations,
                written.assets,
                written.out.display()
            )];
            human.extend(warning_lines(&checked.report));
            Outcome {
                exit: 0,
                json: json!({
                    "command": "build",
                    "ok": true,
                    "out": written.out.display().to_string(),
                    "operations": written.operations,
                    "assets": written.assets,
                    "warnings": checked.report.warnings,
                    "stats": checked.report.stats,
                }),
                human,
            }
        }
        Err(error) => error_outcome("build", error),
    }
}

fn root_command(command: RootCommand) -> Outcome {
    match command {
        RootCommand::Init { path, replace } => root_init(&path, replace),
        RootCommand::Use { path } => root_use(&path),
        RootCommand::Show => root_status("root show"),
        RootCommand::Status => root_status("root status"),
    }
}

fn root_init(path: &Path, replace: bool) -> Outcome {
    match Root::init(path, replace) {
        Ok(outcome) => {
            let mut human = vec![format!(
                "reinforce-kit root init: created root at {} (root_id {})",
                outcome.root.path.display(),
                outcome.root.root_id
            )];
            if outcome.replaced {
                human.push("the previously active root was left untouched".to_owned());
            }
            data_outcome(
                "root init",
                json!({
                    "root": outcome.root.path.display().to_string(),
                    "root_id": outcome.root.root_id.to_string(),
                    "created": true,
                    "replaced": outcome.replaced,
                }),
                human,
            )
        }
        Err(error) => error_outcome("root init", error),
    }
}

fn root_use(path: &Path) -> Outcome {
    let switched = Root::open_at(path, None).and_then(|root| {
        config::store_root(&root.path)?;
        let config = Config {
            root: root.path.clone(),
            root_id: root.root_id,
        };
        config.save().map(|()| root)
    });
    match switched {
        Ok(root) => data_outcome(
            "root use",
            json!({
                "root": root.path.display().to_string(),
                "root_id": root.root_id.to_string(),
            }),
            vec![format!(
                "reinforce-kit root use: {} is now the active root (root_id {})",
                root.path.display(),
                root.root_id
            )],
        ),
        Err(error) => error_outcome("root use", error),
    }
}

fn root_status(command: &str) -> Outcome {
    match Root::open().and_then(|root| root.status()) {
        Ok(status) => {
            let mut human = vec![format!(
                "reinforce-kit {command}: {} (root_id {})",
                status.root, status.root_id
            )];
            human.push(format!("created: {}", status.created_at));
            for section in &status.sections {
                let mut line = format!(
                    "{}: {} file(s), {} directory(ies), {} B",
                    section.name, section.files, section.directories, section.bytes
                );
                if section.links > 0 {
                    line.push_str(&format!(", {} link(s) not followed", section.links));
                }
                if section.linked {
                    line.push_str(" (the section itself is a link; not followed)");
                }
                human.push(line);
            }
            human.extend(filesystem_lines(&status.filesystem));
            human.push(match status.available_bytes {
                Some(bytes) => format!("available: {}", format_bytes(bytes)),
                None => "available: unknown".to_owned(),
            });
            match serde_json::to_value(&status) {
                Ok(value) => data_outcome(command, value, human),
                Err(error) => error_outcome(
                    command,
                    Error::Environment(format!("cannot serialize root status: {error}")),
                ),
            }
        }
        Err(error) => error_outcome(command, error),
    }
}

fn gc_command(yes: bool) -> Outcome {
    let opened = Root::open().and_then(|root| gc::plan(&root).map(|plan| (root, plan)));
    let (root, plan) = match opened {
        Ok(opened) => opened,
        Err(error) => return error_outcome("gc", error),
    };
    let root_path = root.path.display().to_string();
    if !yes {
        let items = plan.items();
        let bytes = plan.bytes();
        let mut human = Vec::new();
        if items.is_empty() {
            human.push("reinforce-kit gc: nothing to delete".to_owned());
        } else {
            for item in &items {
                human.push(format!(
                    "would remove: {} ({}, {})",
                    item.path,
                    kind_label(item.kind),
                    format_bytes(item.bytes)
                ));
            }
            human.push(format!(
                "reinforce-kit gc: dry run; {} item(s), {} would be freed. Pass --yes to delete",
                items.len(),
                format_bytes(bytes)
            ));
        }
        return data_outcome(
            "gc",
            json!({
                "root": root_path,
                "dry_run": true,
                "items": items,
                "bytes": bytes,
            }),
            human,
        );
    }
    let removed = match gc::apply(&root, &plan) {
        Ok(removed) => removed,
        Err(error) => return error_outcome("gc", error),
    };
    let bytes: u64 = removed.iter().map(|item| item.bytes).sum();
    let mut human = Vec::new();
    if removed.is_empty() {
        human.push("reinforce-kit gc: nothing to delete".to_owned());
    } else {
        for item in &removed {
            human.push(format!(
                "removed: {} ({}, {})",
                item.path,
                kind_label(item.kind),
                format_bytes(item.bytes)
            ));
        }
        human.push(format!(
            "reinforce-kit gc: deleted {} item(s), {} freed",
            removed.len(),
            format_bytes(bytes)
        ));
    }
    data_outcome(
        "gc",
        json!({
            "root": root_path,
            "dry_run": false,
            "items": removed,
            "bytes": bytes,
        }),
        human,
    )
}

fn doctor_command(facts: Option<PathBuf>) -> Outcome {
    let detected = match facts {
        Some(path) => doctor::read_facts(&path),
        None => doctor::detect(),
    };
    let facts = match detected {
        Ok(facts) => facts,
        Err(error) => return error_outcome("doctor", error),
    };
    let candidates = doctor::decide(&facts);
    let human = doctor_lines(&facts, &candidates);
    match serde_json::to_value(&facts) {
        Ok(value) => data_outcome(
            "doctor",
            json!({ "facts": value, "candidates": candidates }),
            human,
        ),
        Err(error) => error_outcome(
            "doctor",
            Error::Environment(format!("cannot serialize facts: {error}")),
        ),
    }
}

fn doctor_lines(facts: &doctor::Facts, candidates: &[doctor::Candidate]) -> Vec<String> {
    let mut lines = vec![format!(
        "reinforce-kit doctor: {} {} ({})",
        facts.os,
        facts.os_version.as_deref().unwrap_or("unknown version"),
        facts.arch
    )];
    lines.push(format!(
        "cpu: {} ({} physical core(s))",
        facts.cpu.as_deref().unwrap_or("unknown"),
        facts
            .cpu_cores
            .map(|cores| cores.to_string())
            .unwrap_or_else(|| "unknown".to_owned())
    ));
    lines.push(format!(
        "memory: {}",
        facts
            .memory_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "unknown".to_owned())
    ));
    lines.push(format!("gpu: {}", gpu_label(&facts.gpu)));
    match &facts.root {
        None => lines.push("root: not configured".to_owned()),
        Some(root) => {
            lines.push(format!("root: {}", root.path));
            if let Some(problem) = &root.problem {
                lines.push(format!("root problem: {problem}"));
            }
            lines.push(format!(
                "available: {}",
                root.available_bytes
                    .map(format_bytes)
                    .unwrap_or_else(|| "unknown".to_owned())
            ));
            if let Some(filesystem) = &root.filesystem {
                lines.extend(filesystem_lines(filesystem));
            }
        }
    }
    lines.push("candidates:".to_owned());
    for candidate in candidates {
        let tier = match candidate.tier {
            doctor::Tier::Recommended => "recommended",
            doctor::Tier::Possible => "possible",
            doctor::Tier::Unavailable => "unavailable",
        };
        let implemented = if candidate.implemented {
            ""
        } else {
            " (not implemented yet)"
        };
        lines.push(format!("  {:<12} {tier}{implemented}", candidate.engine));
        for reason in &candidate.reasons {
            lines.push(format!("    - {reason}"));
        }
    }
    lines
}

fn gpu_label(gpu: &doctor::Gpu) -> String {
    let vendor = gpu.vendor.as_deref().unwrap_or("unknown");
    let name = gpu.name.as_deref().unwrap_or("unknown model");
    match gpu.metal {
        Some(true) => format!("{vendor} {name} (Metal)"),
        _ => format!("{vendor} {name}"),
    }
}

fn filesystem_lines(report: &FilesystemReport) -> Vec<String> {
    let case = match report.case_sensitive {
        Some(true) => "case-sensitive",
        Some(false) => "case-insensitive",
        None => "case sensitivity unknown",
    };
    let mut lines = vec![format!(
        "filesystem: symlink {}; hardlink {}; executable permission {}; {case}",
        report.symlink.describe(),
        report.hardlink.describe(),
        report.exec_permission.describe()
    )];
    lines.push(if report.engines_usable {
        "engines/runtimes: can live on this filesystem".to_owned()
    } else {
        "engines/runtimes: cannot live on this filesystem".to_owned()
    });
    if let Some(note) = &report.note {
        lines.push(format!("note: {note}"));
    }
    lines
}

fn kind_label(kind: gc::GcKind) -> &'static str {
    match kind {
        gc::GcKind::File => "file",
        gc::GcKind::Directory => "directory",
        gc::GcKind::Link => "link",
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Builds the regular JSON object for a command that succeeded: the data fields
/// plus `command` and `ok`.
fn data_outcome(command: &str, data: Value, human: Vec<String>) -> Outcome {
    let mut map = match data {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("data".to_owned(), other);
            map
        }
    };
    map.insert("command".to_owned(), Value::String(command.to_owned()));
    map.insert("ok".to_owned(), Value::Bool(true));
    Outcome {
        exit: 0,
        json: Value::Object(map),
        human,
    }
}

fn error_outcome(command: &str, error: Error) -> Outcome {
    let file = match &error {
        Error::Io { path, .. } => Some(path.clone()),
        _ => None,
    };
    let diagnostic = Diagnostic::error(file, "", error.to_string());
    Outcome {
        exit: error.exit_code(),
        json: json!({
            "command": command,
            "ok": false,
            "errors": [diagnostic],
        }),
        human: vec![format!("reinforce-kit {command}: {error}")],
    }
}
fn report_outcome(command: &str, report: &CheckReport, extra: Value) -> Outcome {
    let mut value = json!({
        "command": command,
        "ok": report.is_ok(),
        "errors": report.errors,
        "warnings": report.warnings,
        "stats": report.stats,
    });
    if let (Value::Object(map), Value::Object(extra)) = (&mut value, extra) {
        for (key, value) in extra {
            map.insert(key, value);
        }
    }
    let status = if report.is_ok() { "ok" } else { "failed" };
    let mut human = vec![format!(
        "reinforce-kit {command}: {status} ({} operation(s), {} error(s), {} warning(s))",
        report.stats.operations,
        report.errors.len(),
        report.warnings.len()
    )];
    for diagnostic in &report.errors {
        human.push(format!("error: {}", describe(diagnostic)));
    }
    human.extend(warning_lines(report));
    human.push(summary_line(report));
    Outcome {
        exit: if report.is_ok() { 0 } else { 1 },
        json: value,
        human,
    }
}

fn warning_lines(report: &CheckReport) -> Vec<String> {
    report
        .warnings
        .iter()
        .map(|diagnostic| format!("warning: {}", describe(diagnostic)))
        .collect()
}

fn describe(diagnostic: &Diagnostic) -> String {
    let location = match (&diagnostic.file, diagnostic.field.is_empty()) {
        (Some(file), true) => file.clone(),
        (Some(file), false) => format!("{}: {}", file, diagnostic.field),
        (None, true) => "-".to_owned(),
        (None, false) => diagnostic.field.clone(),
    };
    format!("{location}: {}", diagnostic.message)
}

fn summary_line(report: &CheckReport) -> String {
    let entities = report
        .stats
        .entities
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(kind, count)| format!("{kind}={count}"))
        .collect::<Vec<_>>()
        .join(" ");
    let answers = report
        .stats
        .answer_sources
        .iter()
        .map(|(source, count)| format!("{source}={count}"))
        .collect::<Vec<_>>()
        .join(" ");
    let unsure = report
        .stats
        .unsure_markers
        .iter()
        .map(|(marker, count)| format!("{marker}={count}"))
        .collect::<Vec<_>>()
        .join(" ");
    let assets = format!(
        "uploaded={} metadata_only={}",
        report.stats.assets.uploaded, report.stats.assets.metadata_only
    );
    format!(
        "stats: entities [{}] assets [{assets}] answers [{answers}] unsure [{unsure}]",
        if entities.is_empty() { "-" } else { &entities }
    )
}
