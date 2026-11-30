//! Command-line surface.
//!
//! `--json` promises exactly one JSON object on stdout and nothing else; every
//! human message goes to stderr. Exit codes follow the toolkit contract:
//! 0 success, 1 a check or validation failure, 2 usage error, 3 environment,
//! IO or network error, 4 remote conflict (not used in this phase).

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use crate::check;
use crate::error::Error;
use crate::manifest::Workspace;
use crate::report::{CheckReport, Diagnostic};

#[derive(Debug, Parser)]
#[command(
    name = "reinforce-kit",
    version,
    about = "Offline toolkit for Reinforce workspaces: init, check and build"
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
