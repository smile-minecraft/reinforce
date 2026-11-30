//! The `push`, `status`, `pull-status`, `login` and `logout` commands.
//!
//! Everything here is a thin shell around [`crate::push`] and
//! [`crate::secret`]: open the workspace, run the same offline check `build`
//! runs, then report one JSON object and a human summary.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::check;
use crate::cli::{Outcome, error_outcome, report_outcome};
use crate::error::Result;
use crate::manifest::Workspace;
use crate::push::{self, Mode, Options, SyncReport};
use crate::remote::Origin;
use crate::secret::{self, KeyringStore, SecretStore};

/// Creates or updates entities on the server as proposals.
pub(crate) fn push(path: Option<PathBuf>, server: Option<String>) -> Outcome {
    sync_command("push", path, server, Mode::Push)
}

/// Shows what `push` would send, without uploading or submitting anything.
pub(crate) fn status(path: Option<PathBuf>, server: Option<String>) -> Outcome {
    sync_command("status", path, server, Mode::Status)
}

fn sync_command(
    command: &str,
    path: Option<PathBuf>,
    server: Option<String>,
    mode: Mode,
) -> Outcome {
    let path = path.unwrap_or_else(|| PathBuf::from("."));
    let workspace = match Workspace::open(&path) {
        Ok(workspace) => workspace,
        Err(error) => return error_outcome(command, error),
    };
    let checked = match check::check_workspace(&workspace) {
        Ok(checked) => checked,
        Err(error) => return error_outcome(command, error),
    };
    if !checked.report.is_ok() {
        return report_outcome(
            command,
            &checked.report,
            json!({ "server": server.clone().unwrap_or_default() }),
        );
    }
    let Some(compiled) = checked.compiled else {
        return report_outcome(
            command,
            &checked.report,
            json!({ "server": server.clone().unwrap_or_default() }),
        );
    };
    let options = Options {
        server,
        ..Options::default()
    };
    match push::sync(&workspace, &compiled, &KeyringStore, mode, &options) {
        Ok(report) => {
            let human = report.human();
            let exit = report.exit_code();
            let mut object = report_object(&report);
            object.insert("ok".to_owned(), json!(exit == 0));
            Outcome {
                exit,
                json: Value::Object(object),
                human,
            }
        }
        Err(error) => error_outcome(command, error),
    }
}

/// Reports the review status of the proposals this workspace submitted.
pub(crate) fn pull_status(path: Option<PathBuf>, server: Option<String>) -> Outcome {
    let command = "pull-status";
    let path = path.unwrap_or_else(|| PathBuf::from("."));
    let workspace = match Workspace::open(&path) {
        Ok(workspace) => workspace,
        Err(error) => return error_outcome(command, error),
    };
    let options = Options {
        server,
        ..Options::default()
    };
    match push::pull_status(&workspace, &KeyringStore, &options) {
        Ok(report) => {
            let human = report.human();
            let mut object = report_object(&report);
            object.insert("ok".to_owned(), json!(true));
            Outcome {
                exit: 0,
                json: Value::Object(object),
                human,
            }
        }
        Err(error) => error_outcome(command, error),
    }
}

fn report_object(report: &SyncReport) -> Map<String, Value> {
    let mut object = match serde_json::to_value(report) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    object.insert("ok".to_owned(), json!(true));
    object
}

/// Stores a token for one server. The token is read from standard input and
/// never from the command line.
pub(crate) fn login(server: String) -> Outcome {
    let command = "login";
    match login_inner(&server) {
        Ok(origin) => Outcome {
            exit: 0,
            json: json!({ "command": command, "ok": true, "server": origin }),
            human: vec![format!(
                "reinforce-kit login: stored a token for {origin} in the system keychain"
            )],
        },
        Err(error) => error_outcome(command, error),
    }
}

fn login_inner(server: &str) -> Result<String> {
    let origin = Origin::parse(server, true)?;
    let token = secret::read_from_stdin()?;
    KeyringStore.set(origin.as_str(), token.expose())?;
    Ok(origin.as_str().to_owned())
}

/// Removes the stored token for one server.
pub(crate) fn logout(server: String) -> Outcome {
    let command = "logout";
    match Origin::parse(&server, true)
        .and_then(|origin| KeyringStore.delete(origin.as_str()).map(|()| origin))
    {
        Ok(origin) => Outcome {
            exit: 0,
            json: json!({ "command": command, "ok": true, "server": origin.as_str() }),
            human: vec![format!(
                "reinforce-kit logout: removed the stored token for {}",
                origin.as_str()
            )],
        },
        Err(error) => error_outcome(command, error),
    }
}
