//! Command-line surface.
//!
//! `--json` promises exactly one JSON object on stdout and nothing else; every
//! human message goes to stderr. Exit codes follow the toolkit contract:
//! 0 success, 1 a check or validation failure, 2 usage error, 3 environment,
//! IO or network error, 4 remote conflict (not used in this phase).

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde_json::{Map, Value, json};

use crate::check;
use crate::cli_parse;
use crate::config::{self, Config};
use crate::doctor;
use crate::error::Error;
use crate::fetch::HttpPolicy;
use crate::gc;
use crate::lock::RootLock;
use crate::manifest::Workspace;
use crate::python;
use crate::relocate;
use crate::report::{CheckReport, Diagnostic};
use crate::root::{FilesystemReport, Root};
use crate::runner;
use crate::sandbox::{self, Isolation, Sandbox};
use crate::tool::{self, Consent};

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
    /// Create or update entities on the server as proposals.
    Push {
        /// Workspace directory (default: current directory).
        path: Option<PathBuf>,
        /// Server origin, e.g. https://reinforce.example; remembered after the
        /// first run.
        #[arg(long)]
        server: Option<String>,
    },
    /// Show what push would send, without uploading or submitting anything.
    Status {
        /// Workspace directory (default: current directory).
        path: Option<PathBuf>,
        /// Server origin; defaults to the one recorded in .kit.
        #[arg(long)]
        server: Option<String>,
    },
    /// Show the review status and notes of the proposals this workspace sent.
    PullStatus {
        /// Workspace directory (default: current directory).
        path: Option<PathBuf>,
        /// Server origin; defaults to the one recorded in .kit.
        #[arg(long)]
        server: Option<String>,
    },
    /// Store a server token in the system keychain; the token is read from
    /// standard input, never from the command line.
    Login {
        /// Server origin the token belongs to.
        #[arg(long)]
        server: String,
    },
    /// Remove the stored token for a server.
    Logout {
        /// Server origin the token belongs to.
        #[arg(long)]
        server: String,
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
        /// Also delete cache/uv, which offline environment rebuilds depend on.
        #[arg(long)]
        include_uv_cache: bool,
    },
    /// Report this machine and the engines it could use.
    Doctor {
        /// Read facts from a JSON file instead of probing this machine.
        #[arg(long, value_name = "FILE")]
        facts: Option<PathBuf>,
    },
    /// Manage pinned tools and run them isolated inside the root.
    Tool {
        #[command(subcommand)]
        command: ToolCommand,
    },
    /// Build and inspect Python engine environments.
    Env {
        #[command(subcommand)]
        command: EnvCommand,
    },
    /// Typeset a TikZ figure body into an SVG inside the workspace.
    Tikz {
        #[command(subcommand)]
        command: TikzCommand,
    },
    /// List, install, verify or remove parsing engines.
    Engine {
        #[command(subcommand)]
        command: EngineCommand,
    },
    /// Parse a PDF from sources/ into parsed/<source>/document.json.
    Parse {
        /// PDF inside the workspace's sources/ directory.
        source: PathBuf,
        /// Workspace directory (default: current directory).
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Parsing engine (default: mineru).
        #[arg(long)]
        engine: Option<String>,
        /// MinerU OCR mode: auto, txt or ocr.
        #[arg(long)]
        ocr_mode: Option<String>,
        /// Pages per cached chunk.
        #[arg(long, default_value_t = 40)]
        chunk_pages: u32,
        /// Parse every page range again instead of reusing the cache.
        #[arg(long)]
        force: bool,
        /// Permit parsing with only the environment redirected.
        #[arg(long)]
        allow_redirected: bool,
    },
    /// Crop a rendered page image using a displayed-page bounding box.
    Crop {
        /// Unrotated page image, e.g. a render produced by a parsing engine.
        #[arg(long)]
        input: PathBuf,
        /// Destination PNG.
        #[arg(long)]
        out: PathBuf,
        /// 1-based physical page number recorded in the report.
        #[arg(long)]
        page: u32,
        /// Four comma-separated coordinates in displayed page units or 0..=1.
        #[arg(long)]
        bbox: String,
        /// Unrotated page size from the PDF MediaBox, as WxH.
        #[arg(long)]
        page_size: Option<String>,
        /// PDF /Rotate value in degrees: 0, 90, 180 or 270.
        #[arg(long, default_value_t = 0)]
        rotate: u16,
    },
    /// Assemble cropped images into a labelled contact sheet.
    Sheet {
        /// Crop image to include; repeat the flag for more images.
        #[arg(long, required = true)]
        input: Vec<PathBuf>,
        /// Destination PNG.
        #[arg(long)]
        out: PathBuf,
        /// Number of cells per row.
        #[arg(long, default_value_t = 3)]
        columns: usize,
        /// Cell width in pixels.
        #[arg(long, default_value_t = 320)]
        cell_width: u32,
        /// Cell height in pixels.
        #[arg(long, default_value_t = 240)]
        cell_height: u32,
        /// Padding around each cell in pixels.
        #[arg(long, default_value_t = 8)]
        padding: u32,
    },
    /// Build and core-validate an interactive_pins block from marker coordinates.
    Pins {
        /// JSON file holding a pin list, with pixel or normalised coordinates.
        #[arg(long)]
        markers: PathBuf,
        /// Base page image.
        #[arg(long)]
        base_image: PathBuf,
        /// Marker/overlay image; its pixel size must match the base.
        #[arg(long)]
        overlay_image: PathBuf,
        /// UUIDv7 of the base image resource.
        #[arg(long)]
        base_id: String,
        /// UUIDv7 of the overlay image resource.
        #[arg(long)]
        overlay_id: String,
    },
    /// Record content files and locked fields before a batch rewrite.
    Snapshot {
        /// Workspace directory.
        #[arg(long)]
        workspace: PathBuf,
        /// Snapshot JSON file to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// Compare a workspace against a snapshot and fail on locked-field changes.
    Compare {
        /// Workspace directory.
        #[arg(long)]
        workspace: PathBuf,
        /// Snapshot JSON file produced by `snapshot`.
        #[arg(long)]
        snapshot: PathBuf,
    },
    /// Internal: read a PDF text layer and write one JSON report.
    #[command(hide = true, name = "internal-text-layer")]
    InternalTextLayer {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        output: PathBuf,
        /// Only report the page count.
        #[arg(long)]
        count_only: bool,
        #[arg(long)]
        first: Option<u32>,
        #[arg(long)]
        last: Option<u32>,
    },
    /// Internal: write a probe file and try a socket inside the sandbox.
    #[command(hide = true, name = "internal-sandbox-probe")]
    InternalSandboxProbe {
        #[arg(long)]
        inside: PathBuf,
        /// A path inside the root but outside the writable run directory.
        #[arg(long)]
        sibling: PathBuf,
        /// The root manifest, which must stay read-only.
        #[arg(long)]
        root_file: PathBuf,
        #[arg(long)]
        outside: PathBuf,
        /// The parent's network namespace on Linux; proves bwrap isolation.
        #[arg(long)]
        parent_netns: Option<String>,
    },
    /// Internal: convert one page of a PDF into an SVG made of paths.
    #[command(hide = true, name = "internal-pdf-svg")]
    InternalPdfSvg {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum ToolCommand {
    /// List pinned tools, their pinned versions and what is installed.
    List,
    /// Download, verify and install a pinned tool.
    Install {
        /// Tool name, e.g. uv.
        name: String,
        /// Confirm the download without an interactive prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Re-hash an installed tool and report any changed file.
    Verify {
        /// Tool name; every pinned tool when omitted.
        name: Option<String>,
    },
    /// Run an installed tool with the isolated environment and a deadline.
    Run {
        /// Tool name, e.g. uv.
        name: String,
        /// Run without network access; requires a working sandbox.
        #[arg(long)]
        offline: bool,
        /// Permit an offline run without a sandbox, labelled redirected.
        #[arg(long)]
        allow_redirected: bool,
        /// Deadline in seconds.
        #[arg(long, default_value_t = 600)]
        timeout: u64,
        /// Arguments passed to the tool verbatim.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum EnvCommand {
    /// Build engines/<name> from a fully hashed requirements file.
    Install {
        /// Environment name, e.g. mineru.
        name: String,
        /// Requirements file where every line carries a SHA-256 hash.
        #[arg(long)]
        lock: PathBuf,
        /// Exact Python version, X.Y.Z.
        #[arg(long)]
        python: String,
        /// Confirm without an interactive prompt.
        #[arg(long)]
        yes: bool,
    },
    /// List environments below engines/.
    List,
    /// Delete engines/<name>.
    Remove {
        /// Environment name.
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum EngineCommand {
    /// List built-in engines, their state and their licences.
    List,
    /// Download, verify and install an engine and its models.
    Install {
        /// Engine name, e.g. mineru.
        name: String,
        /// Confirm the download without an interactive prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Re-hash an installed engine and its models.
    Verify {
        /// Engine name.
        name: String,
    },
    /// Delete an engine's environment and models.
    Remove {
        /// Engine name.
        name: String,
        /// Confirm the deletion without an interactive prompt.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum TikzCommand {
    /// Download the pinned TeX engine and CJK font and prime the offline bundle.
    Install {
        /// Confirm the download without an interactive prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Report the engine, font, bundle and figure cache without starting anything.
    Status,
    /// Typeset one figure body into an SVG inside the workspace.
    Render {
        /// Figure body (.tex or .tikz) inside the workspace.
        source: PathBuf,
        /// Workspace directory (default: current directory).
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// SVG destination inside the workspace (default: assets/<stem>.svg).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Render again even when the cache holds this figure.
        #[arg(long)]
        force: bool,
        /// Permit a render with only the environment redirected.
        #[arg(long)]
        allow_redirected: bool,
        /// Deadline for typesetting, in seconds.
        #[arg(long, default_value_t = crate::tikz::DEFAULT_TIMEOUT_SECS)]
        timeout: u64,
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
    /// Adopt a root that was moved to a new path and rebuild its environments.
    Relocate {
        /// New location of the same root directory.
        path: PathBuf,
    },
}

pub(crate) struct Outcome {
    pub(crate) exit: i32,
    pub(crate) json: Value,
    pub(crate) human: Vec<String>,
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
        Command::Push { path, server } => crate::cli_push::push(path, server),
        Command::Status { path, server } => crate::cli_push::status(path, server),
        Command::PullStatus { path, server } => crate::cli_push::pull_status(path, server),
        Command::Login { server } => crate::cli_push::login(server),
        Command::Logout { server } => crate::cli_push::logout(server),
        Command::Root { command } => root_command(command),
        Command::Gc {
            yes,
            include_uv_cache,
        } => gc_command(yes, include_uv_cache),
        Command::Doctor { facts } => doctor_command(facts),
        Command::Tool { command } => tool_command(command),
        Command::Env { command } => env_command(command),
        Command::Tikz { command } => tikz_command(command),
        Command::Engine { command } => cli_parse::engine_command(command),
        Command::Parse {
            source,
            workspace,
            engine,
            ocr_mode,
            chunk_pages,
            force,
            allow_redirected,
        } => cli_parse::parse_command(
            workspace,
            source,
            engine,
            ocr_mode,
            chunk_pages,
            force,
            allow_redirected,
        ),
        Command::Crop {
            input,
            out,
            page,
            bbox,
            page_size,
            rotate,
        } => crate::cli_authoring::crop_command(
            input,
            out,
            page,
            &bbox,
            page_size.as_deref(),
            rotate,
        ),
        Command::Sheet {
            input,
            out,
            columns,
            cell_width,
            cell_height,
            padding,
        } => crate::cli_authoring::sheet_command(
            input,
            out,
            columns,
            cell_width,
            cell_height,
            padding,
        ),
        Command::Pins {
            markers,
            base_image,
            overlay_image,
            base_id,
            overlay_id,
        } => crate::cli_authoring::pins_command(
            markers,
            base_image,
            overlay_image,
            &base_id,
            &overlay_id,
        ),
        Command::Snapshot { workspace, out } => {
            crate::cli_authoring::snapshot_command(&workspace, out)
        }
        Command::Compare {
            workspace,
            snapshot,
        } => crate::cli_authoring::compare_command(&workspace, snapshot),
        Command::InternalTextLayer {
            input,
            output,
            count_only,
            first,
            last,
        } => {
            return match crate::engine::text_layer::internal_extract(
                &input, &output, count_only, first, last,
            ) {
                Ok(()) => 0,
                Err(message) => {
                    eprintln!("text-layer: {message}");
                    1
                }
            };
        }
        Command::InternalSandboxProbe {
            inside,
            sibling,
            root_file,
            outside,
            parent_netns,
        } => {
            return match sandbox::probe_inside(
                &inside,
                &sibling,
                &root_file,
                &outside,
                parent_netns.as_deref(),
            ) {
                Ok(()) => 0,
                Err(message) => {
                    eprintln!("sandbox probe: {message}");
                    1
                }
            };
        }
        Command::InternalPdfSvg { input, output } => {
            return match crate::pdf_svg::convert_to_svg(&input, &output) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("pdf-svg: {error}");
                    1
                }
            };
        }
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
        RootCommand::Relocate { path } => root_relocate(&path),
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

fn gc_command(yes: bool, include_uv_cache: bool) -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("gc", error),
    };
    // Deleting must not race an install or a running tool, and the lock is
    // taken before the plan so what is listed is what can be deleted.
    let _lock = if yes {
        match RootLock::exclusive(&root) {
            Ok(lock) => Some(lock),
            Err(error) => return error_outcome("gc", error),
        }
    } else {
        None
    };
    let plan = match gc::plan(&root, include_uv_cache) {
        Ok(plan) => plan,
        Err(error) => return error_outcome("gc", error),
    };
    let root_path = root.path.display().to_string();
    if !yes {
        let items = plan.items();
        let bytes = plan.bytes();
        let retained = &plan.retained;
        let mut human = Vec::new();
        for kept in retained {
            human.push(format!("retained: {} ({})", kept.path, kept.reason));
        }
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
                "retained": retained,
            }),
            human,
        );
    }
    let retained = plan.retained.clone();
    let removed = match gc::apply(&root, &plan) {
        Ok(removed) => removed,
        Err(error) => return error_outcome("gc", error),
    };
    let bytes: u64 = removed.iter().map(|item| item.bytes).sum();
    let mut human = Vec::new();
    for kept in &retained {
        human.push(format!("retained: {} ({})", kept.path, kept.reason));
    }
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
            "retained": retained,
        }),
        human,
    )
}

fn root_relocate(path: &Path) -> Outcome {
    match relocate::relocate(path) {
        Ok(outcome) => {
            let mut human = vec![format!(
                "reinforce-kit root relocate: {} is now the active root (root_id {})",
                outcome.root, outcome.root_id
            )];
            if outcome.environments.is_empty() {
                human.push("no engine environments to rebuild".to_owned());
            }
            for environment in &outcome.environments {
                if environment.rebuilt {
                    human.push(format!(
                        "rebuilt environment {} from its recorded lock",
                        environment.name
                    ));
                } else {
                    human.push(format!(
                        "FAILED to rebuild environment {}: {}",
                        environment.name,
                        environment.problem.as_deref().unwrap_or("unknown error")
                    ));
                }
            }
            if outcome.failed > 0 {
                human.push(
                    "the settings point at the new root; fix the reported problem and run `reinforce-kit root relocate <path>` again"
                        .to_owned(),
                );
            }
            let failed = outcome.failed > 0;
            let mut json = serde_json::to_value(&outcome).unwrap_or(Value::Null);
            if let Value::Object(map) = &mut json {
                map.insert("command".to_owned(), json!("root relocate"));
                map.insert("ok".to_owned(), json!(!failed));
            }
            Outcome {
                exit: if failed { 1 } else { 0 },
                json,
                human,
            }
        }
        Err(error) => error_outcome("root relocate", error),
    }
}

fn tool_command(command: ToolCommand) -> Outcome {
    match command {
        ToolCommand::List => tool_list(),
        ToolCommand::Install { name, yes } => tool_install(&name, yes),
        ToolCommand::Verify { name } => tool_verify(name.as_deref()),
        ToolCommand::Run {
            name,
            offline,
            allow_redirected,
            timeout,
            args,
        } => tool_run(&name, offline, allow_redirected, timeout, &args),
    }
}

fn tool_list() -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("tool list", error),
    };
    let states = tool::list(&root);
    let mut human = Vec::new();
    for state in &states {
        if !state.installed {
            human.push(format!(
                "{} {}: not installed (license {}); install with `reinforce-kit tool install {}`",
                state.tool, state.version, state.license, state.tool
            ));
            continue;
        }
        if state.verified {
            human.push(format!(
                "{} {}: installed and verified ({}; license {})",
                state.tool,
                state.version,
                state.target.as_deref().unwrap_or("unknown target"),
                state.license
            ));
        } else {
            human.push(format!(
                "{} {}: installed but verification failed; run `reinforce-kit tool verify {}`",
                state.tool, state.version, state.tool
            ));
        }
    }
    for tool in &tool::TOOLS {
        human.push(format!(
            "{}: {} {} - source {} (license {})",
            tool.name, tool.summary, tool.version, tool.releases, tool.license
        ));
    }
    match serde_json::to_value(&states) {
        Ok(value) => data_outcome("tool list", json!({ "tools": value }), human),
        Err(error) => error_outcome(
            "tool list",
            Error::Environment(format!("cannot serialize the tool list: {error}")),
        ),
    }
}

fn tool_install(name: &str, yes: bool) -> Outcome {
    let Some(tool) = tool::find(name) else {
        return error_outcome(
            "tool install",
            Error::Usage(format!(
                "unknown tool `{name}`; pinned tools: {}",
                tool::TOOLS
                    .iter()
                    .map(|tool| tool.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        );
    };
    let source = match tool::platform_source(tool) {
        Ok(source) => source,
        Err(error) => return error_outcome("tool install", error),
    };
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("tool install", error),
    };
    let details = vec![
        format!("tool: {} {}", tool.name, tool.version),
        format!("platform: {}", source.target),
        format!("source: {}", source.url),
        format!(
            "size: {} bytes ({})",
            source.size,
            format_bytes(source.size)
        ),
        format!("license: {} ({})", tool.license, tool.license_url),
        format!("releases: {}", tool.releases),
    ];
    let consent = match confirm(yes, &details) {
        Ok(consent) => consent,
        Err(error) => return error_outcome("tool install", error),
    };
    match tool::install(&root, tool, consent, &HttpPolicy::secure()) {
        Ok(outcome) => {
            let mut human = details;
            if outcome.already_installed {
                human.push(format!(
                    "reinforce-kit tool install: {} {} is already installed and verified; nothing downloaded",
                    outcome.tool, outcome.version
                ));
            } else {
                if outcome.replaced_damaged {
                    human.push(
                        "the previous installation failed verification and was replaced".to_owned(),
                    );
                }
                human.push(format!(
                    "reinforce-kit tool install: installed {} {} at {} ({} file(s), {})",
                    outcome.tool,
                    outcome.version,
                    root.path
                        .join("runtimes")
                        .join(&outcome.tool)
                        .join(&outcome.version)
                        .display(),
                    outcome.files,
                    format_bytes(outcome.bytes)
                ));
            }
            match serde_json::to_value(&outcome) {
                Ok(value) => data_outcome("tool install", value, human),
                Err(error) => error_outcome(
                    "tool install",
                    Error::Environment(format!("cannot serialize the install result: {error}")),
                ),
            }
        }
        Err(error) => error_outcome("tool install", error),
    }
}

fn tool_verify(name: Option<&str>) -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("tool verify", error),
    };
    let selected: Vec<&tool::Tool> = match name {
        Some(name) => match tool::find(name) {
            Some(tool) => vec![tool],
            None => {
                return error_outcome(
                    "tool verify",
                    Error::Usage(format!(
                        "unknown tool `{name}`; pinned tools: {}",
                        tool::TOOLS
                            .iter()
                            .map(|tool| tool.name)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                );
            }
        },
        None => tool::TOOLS.iter().collect(),
    };
    let mut reports = Vec::new();
    let mut problems = 0usize;
    let mut human = Vec::new();
    for tool in selected {
        match tool::verify_pinned(&root, tool) {
            Ok(report) => {
                if report.ok() {
                    human.push(format!(
                        "{} {}: verified ({} file(s), {})",
                        report.tool,
                        report.version,
                        report.files,
                        format_bytes(report.bytes)
                    ));
                } else {
                    human.push(format!(
                        "{} {}: verification failed ({} problem(s))",
                        report.tool,
                        report.version,
                        report.problems.len()
                    ));
                    for problem in &report.problems {
                        human.push(format!("  - {problem}"));
                    }
                }
                problems += report.problems.len();
                if !report.installed {
                    problems += 1;
                }
                reports.push(report);
            }
            Err(error) => return error_outcome("tool verify", error),
        }
    }
    if problems > 0 {
        human.push(
            "reinstall with `reinforce-kit tool install <name> --yes` to replace a damaged tool"
                .to_owned(),
        );
    }
    match serde_json::to_value(&reports) {
        Ok(value) => Outcome {
            exit: if problems == 0 { 0 } else { 1 },
            json: json!({
                "command": "tool verify",
                "ok": problems == 0,
                "reports": value,
                "problems": problems,
            }),
            human,
        },
        Err(error) => error_outcome(
            "tool verify",
            Error::Environment(format!("cannot serialize the verification: {error}")),
        ),
    }
}

fn tool_run(
    name: &str,
    offline: bool,
    allow_redirected: bool,
    timeout_seconds: u64,
    args: &[String],
) -> Outcome {
    let Some(tool) = tool::find(name) else {
        return error_outcome(
            "tool run",
            Error::Usage(format!(
                "unknown tool `{name}`; pinned tools: {}",
                tool::TOOLS
                    .iter()
                    .map(|tool| tool.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        );
    };
    if timeout_seconds == 0 {
        return error_outcome(
            "tool run",
            Error::Usage("--timeout must be at least one second".to_owned()),
        );
    }
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("tool run", error),
    };
    // The sandbox is an offline feature: a normal run needs the network, so it
    // only redirects the environment.
    let sandbox = if offline {
        Sandbox::detect(&root)
    } else {
        Sandbox::redirected("a run with network access only redirects the environment")
    };
    if offline && sandbox.isolation() != Isolation::Sandboxed && !allow_redirected {
        return error_outcome(
            "tool run",
            Error::Environment(format!(
                "offline runs require a working sandbox, but this machine is at isolation `{}`: {}. Install bubblewrap, or pass --allow-redirected to run with only the environment redirected",
                sandbox.isolation().as_str(),
                sandbox.reason()
            )),
        );
    }
    // Verify and execute under one shared lock, so gc cannot remove the run
    // directory between the check and the run.
    let shared = match RootLock::shared(&root) {
        Ok(lock) => lock,
        Err(error) => return error_outcome("tool run", error),
    };
    match tool::verify_pinned(&root, tool) {
        Ok(report) if report.ok() => {}
        // Let `pinned_binary` explain a missing installation.
        Ok(report) if !report.installed => {}
        Ok(report) => {
            return error_outcome(
                "tool run",
                Error::Environment(format!(
                    "{} {} failed verification and was not run: {}",
                    report.tool,
                    report.version,
                    report.problems.join("; ")
                )),
            );
        }
        Err(error) => return error_outcome("tool run", error),
    }
    let program = match runner::pinned_binary(&root, tool) {
        Ok(program) => program,
        Err(error) => return error_outcome("tool run", error),
    };
    let spec = runner::RunSpec::new(
        program,
        args.to_vec(),
        format!("tool-{}", tool.name),
        Duration::from_secs(timeout_seconds),
        offline,
    );
    match runner::run_with(&root, &sandbox, &spec, &shared) {
        Ok(outcome) => {
            let redirected = outcome.isolation == Isolation::Redirected;
            let mut human = Vec::new();
            if redirected {
                human.push(format!(
                    "isolation: redirected (only the environment is isolated); {}",
                    sandbox.reason()
                ));
            } else {
                human.push(format!(
                    "isolation: sandboxed via {}",
                    sandbox.kind().as_str()
                ));
            }
            if let Some(log) = &outcome.log {
                human.push(format!("log: {}", log.display()));
            }
            human.extend(
                outcome
                    .stderr_tail
                    .lines()
                    .filter(|line| !line.is_empty())
                    .map(|line| format!("stderr: {line}")),
            );
            human.extend(
                outcome
                    .stdout_tail
                    .lines()
                    .filter(|line| !line.is_empty())
                    .map(|line| format!("stdout: {line}")),
            );
            if outcome.timed_out {
                human.push(format!(
                    "timed out after {timeout_seconds} seconds; the whole process tree was stopped"
                ));
            }
            if outcome.cancelled {
                human.push("interrupted; the whole process tree was stopped".to_owned());
            }
            if outcome.output_limit_exceeded {
                human.push("output limit exceeded; the process tree was stopped".to_owned());
            }
            if outcome.output_incomplete {
                human.push(
                    "output may be incomplete: a descendant kept a pipe open after the tree was stopped"
                        .to_owned(),
                );
            }
            // A child's own exit status is data, not this CLI's vocabulary:
            // any non-zero child becomes exit 1 and its code stays in the JSON.
            let exit = if outcome.timed_out || outcome.cancelled || outcome.output_limit_exceeded {
                3
            } else if outcome.success {
                0
            } else {
                1
            };
            Outcome {
                exit,
                json: json!({
                    "command": "tool run",
                    "ok": outcome.success,
                    "tool": tool.name,
                    "args": args,
                    "exit_code": outcome.exit_code,
                    "timed_out": outcome.timed_out,
                    "cancelled": outcome.cancelled,
                    "output_limit_exceeded": outcome.output_limit_exceeded,
                    "output_incomplete": outcome.output_incomplete,
                    "stdout": outcome.stdout_tail,
                    "stderr": outcome.stderr_tail,
                    "duration_ms": outcome.duration_ms,
                    "isolation": outcome.isolation,
                    "sandboxed": outcome.isolation == Isolation::Sandboxed,
                    "sandbox": sandbox.kind().as_str(),
                    "sandbox_reason": sandbox.reason(),
                    "log": outcome.log.as_ref().map(|path| path.display().to_string()),
                }),
                human,
            }
        }
        Err(error) => error_outcome("tool run", error),
    }
}

fn env_command(command: EnvCommand) -> Outcome {
    match command {
        EnvCommand::Install {
            name,
            lock,
            python,
            yes,
        } => env_install(&name, &lock, &python, yes),
        EnvCommand::List => env_list(),
        EnvCommand::Remove { name } => env_remove(&name),
    }
}

fn tikz_command(command: crate::cli::TikzCommand) -> Outcome {
    use crate::cli::TikzCommand;
    match command {
        TikzCommand::Install { yes } => crate::cli_tikz::install(yes),
        TikzCommand::Status => crate::cli_tikz::status(),
        TikzCommand::Render {
            source,
            workspace,
            out,
            force,
            allow_redirected,
            timeout,
        } => crate::cli_tikz::render(workspace, source, out, force, allow_redirected, timeout),
    }
}

fn env_install(name: &str, lock: &Path, python_version: &str, yes: bool) -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("env install", error),
    };
    let lock_text = match std::fs::read_to_string(lock) {
        Ok(text) => text,
        Err(error) => {
            return error_outcome("env install", Error::io(lock.display(), error));
        }
    };
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    sha2::Digest::update(&mut hasher, lock_text.as_bytes());
    let digest: String = sha2::Digest::finalize(hasher)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let details = vec![
        format!("environment: {name} (engines/{name}/)"),
        format!("python: {python_version} (managed, inside the root)"),
        format!("lock: {} (sha256 {digest})", lock.display()),
        "packages will be downloaded from the package index into the root; the user's python is never used"
            .to_owned(),
    ];
    let consent = match confirm(yes, &details) {
        Ok(consent) => consent,
        Err(error) => return error_outcome("env install", error),
    };
    match python::install(&root, name, lock, python_version, consent) {
        Ok(outcome) => {
            let mut human = details;
            human.push(format!(
                "reinforce-kit env install: built {} with {} package(s) at {}",
                outcome.name, outcome.packages, outcome.path
            ));
            match serde_json::to_value(&outcome) {
                Ok(value) => data_outcome("env install", value, human),
                Err(error) => error_outcome(
                    "env install",
                    Error::Environment(format!("cannot serialize the result: {error}")),
                ),
            }
        }
        Err(error) => error_outcome("env install", error),
    }
}

fn env_list() -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("env list", error),
    };
    let states = python::list(&root);
    let mut human = Vec::new();
    if states.is_empty() {
        human.push("no engine environments are installed".to_owned());
    }
    for state in &states {
        match &state.problem {
            Some(problem) => human.push(format!("{}: damaged: {problem}", state.name)),
            None => {
                let python = if state.python_present {
                    state.python.clone()
                } else {
                    format!("{} (missing interpreter)", state.python)
                };
                human.push(format!(
                    "{}: python {python}, {} package(s), uv {}",
                    state.name, state.packages, state.uv_version
                ));
            }
        }
    }
    match serde_json::to_value(&states) {
        Ok(value) => data_outcome("env list", json!({ "environments": value }), human),
        Err(error) => error_outcome(
            "env list",
            Error::Environment(format!("cannot serialize the environments: {error}")),
        ),
    }
}

fn env_remove(name: &str) -> Outcome {
    let root = match Root::open() {
        Ok(root) => root,
        Err(error) => return error_outcome("env remove", error),
    };
    match python::remove(&root, name) {
        Ok(path) => data_outcome(
            "env remove",
            json!({ "name": name, "path": path.display().to_string() }),
            vec![format!(
                "reinforce-kit env remove: deleted {}",
                path.display()
            )],
        ),
        Err(error) => error_outcome("env remove", error),
    }
}

/// Prints what a command is about to do and asks for confirmation. Without a
/// terminal, `--yes` is the only way to proceed.
pub(crate) fn confirm(yes: bool, details: &[String]) -> crate::Result<Consent> {
    if yes {
        return Ok(Consent::Granted);
    }
    let mut stderr = std::io::stderr();
    for line in details {
        let _ = writeln!(stderr, "{line}");
    }
    if !std::io::stdin().is_terminal() {
        return Err(Error::Usage(
            "confirmation required: standard input is not a terminal; pass --yes to proceed non-interactively"
                .to_owned(),
        ));
    }
    let _ = write!(stderr, "proceed? [y/N] ");
    let _ = stderr.flush();
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|error| Error::Environment(format!("cannot read the confirmation: {error}")))?;
    if answer.trim().eq_ignore_ascii_case("y") || answer.trim().eq_ignore_ascii_case("yes") {
        Ok(Consent::Granted)
    } else {
        Ok(Consent::Refused)
    }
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
    match &facts.isolation {
        None => lines.push("isolation: unknown (no root to probe)".to_owned()),
        Some(isolation) => lines.push(format!(
            "isolation: {} via {} ({})",
            isolation.level.as_str(),
            isolation.kind,
            if isolation.measured {
                "measured on this machine"
            } else {
                "platform default"
            }
        )),
    }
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

pub(crate) fn format_bytes(bytes: u64) -> String {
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
pub(crate) fn data_outcome(command: &str, data: Value, human: Vec<String>) -> Outcome {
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

pub(crate) fn error_outcome(command: &str, error: Error) -> Outcome {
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
pub(crate) fn report_outcome(command: &str, report: &CheckReport, extra: Value) -> Outcome {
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
