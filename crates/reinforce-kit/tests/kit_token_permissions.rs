//! A token that may not publish cannot push a workspace.
//!
//! `push` submits workspace content as public. Without the `publish`
//! permission the server would read the same batch as a private write, which is
//! not what the workspace describes, so the run fails instead of quietly
//! storing private rows.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use reinforce_server::config::{AuthMode, ServeArgs};
use serde_json::{Value, json};

const OWNER_SETUP_TOKEN: &str = "kit-permission-setup-token";
const OWNER_PASSWORD: &str = "owner-password-1";
const MEMBER_PASSWORD: &str = "member-password-1";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("reinforce-kit-token-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("create test directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One blocking HTTP call; the server runs on a loopback port.
fn http(
    method: &str,
    url: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    token: Option<&str>,
) -> (u16, Value, Option<String>) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();
    macro_rules! headers {
        ($request:expr) => {{
            let mut request = $request.header("content-type", "application/json");
            if let Some(cookie) = cookie {
                request = request.header("cookie", cookie);
            }
            if let Some(token) = token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            request
        }};
    }
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let sent = match method {
        "GET" => headers!(agent.get(url)).call(),
        "POST" => headers!(agent.post(url)).send(payload.as_bytes()),
        "PUT" => headers!(agent.put(url)).send(payload.as_bytes()),
        other => panic!("unsupported method {other}"),
    };
    let response = match sent {
        Ok(response) => response,
        Err(error) => panic!("{method} {url}: {error}"),
    };
    let status = response.status().as_u16();
    let cookie = response
        .headers()
        .get("set-cookie")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or_default().to_owned());
    let mut response = response;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_vec()
        .unwrap_or_default();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        cookie,
    )
}

fn login(origin: &str, username: &str, password: &str) -> String {
    let (status, body, cookie) = http(
        "POST",
        &format!("{origin}/api/auth/login"),
        Some(json!({ "username": username, "password": password })),
        None,
        None,
    );
    assert_eq!(status, 200, "login {username}: {body}");
    cookie.expect("session cookie")
}

fn write_workspace(root: &Path) {
    // Use the kit's own `init` so the manifest always matches this build.
    let parent = root.parent().expect("parent directory");
    let output = Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
        .current_dir(parent)
        .args([
            "init",
            root.to_str().expect("path"),
            "--subject",
            "physiology",
            "--json",
        ])
        .output()
        .expect("run reinforce-kit init");
    assert!(output.status.success(), "init failed: {output:?}");
    std::fs::create_dir_all(root.join("content/cards")).expect("cards directory");
    std::fs::write(
        root.join("content/cards/basics.toml"),
        "title = \"Membrane basics\"\nstatus = \"draft\"\n\n[[blocks]]\ntype = \"markdown\"\ntext = \"body\"\n",
    )
    .expect("card");
}

fn push(root: &Path, origin: &str, token: &str, config: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
        .current_dir(root)
        .env("REINFORCE_TOKEN", token)
        .env("REINFORCE_KIT_CONFIG", config)
        .args(["push", ".", "--server", origin, "--json"])
        .output()
        .expect("run reinforce-kit")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_without_publish_is_refused_instead_of_writing_private_rows() {
    let directory = TempDir::new();
    let config = ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 0,
        db: directory.0.join("reinforce.db"),
        blobs: directory.0.join("blobs"),
        fonts: directory.0.join("fonts"),
        auth: AuthMode::Invite,
        demo: false,
    };
    let state = reinforce_server::state::AppState::open(&config)
        .await
        .expect("open state");
    state
        .with_db(|database| {
            reinforce_core::subject_groups_store::create_subject_group(
                database.connection(),
                None,
                "Medicine",
                &["physiology".to_owned()],
                0,
                None,
                reinforce_core::Timestamp::now(),
            )?;
            Ok(())
        })
        .await
        .expect("subject group");
    let hash = reinforce_server::auth::hash_token(OWNER_SETUP_TOKEN);
    state
        .with_db(move |database| {
            reinforce_core::auth::set_setting(
                database.connection(),
                "owner_setup_token_hash",
                &hash,
            )?;
            Ok(())
        })
        .await
        .expect("setup token");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let app = reinforce_server::app(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (status, body, _) = http(
        "POST",
        &format!("{origin}/api/auth/owner/setup"),
        Some(json!({
            "token": OWNER_SETUP_TOKEN,
            "username": "owner",
            "password": OWNER_PASSWORD,
        })),
        None,
        None,
    );
    assert_eq!(status, 200, "owner setup: {body}");
    let owner = login(&origin, "owner", OWNER_PASSWORD);
    let (status, invite, _) = http(
        "POST",
        &format!("{origin}/api/auth/invites"),
        Some(json!({ "role": "contributor" })),
        Some(&owner),
        None,
    );
    assert_eq!(status, 200, "invite: {invite}");
    let code = invite["code"].as_str().expect("invite code").to_owned();
    let (status, body, _) = http(
        "POST",
        &format!("{origin}/api/auth/register"),
        Some(json!({
            "invite_code": code,
            "username": "member",
            "password": MEMBER_PASSWORD,
        })),
        None,
        None,
    );
    assert_eq!(status, 200, "register: {body}");
    let member = login(&origin, "member", MEMBER_PASSWORD);
    let (status, created, _) = http(
        "POST",
        &format!("{origin}/api/auth/agent-tokens"),
        Some(json!({
            "name": "kit-bot",
            "permissions": ["read", "write", "upload"]
        })),
        Some(&member),
        None,
    );
    assert_eq!(status, 200, "create token: {created}");
    let token = created["token"].as_str().expect("token").to_owned();

    let workspace = TempDir::new();
    let root = workspace.0.join("ws");
    write_workspace(&root);
    let output = push(&root, &origin, &token, &directory.0.join("kit-config.json"));
    let json: Value = serde_json::from_slice(&output.stdout).expect("push json");
    assert_eq!(
        output.status.code(),
        Some(3),
        "a token that may not publish cannot push a workspace: {output:?}"
    );
    assert_eq!(json["ok"], false, "{json}");
    assert!(
        json.to_string().contains("403"),
        "the refusal names the permission the token lacks: {json}"
    );

    // Nothing was written: the workspace content never became private rows.
    let stored = state
        .with_db(|database| {
            let count: i64 = database
                .connection()
                .query_row("SELECT COUNT(*) FROM knowledge_cards", [], |row| row.get(0))
                .map_err(reinforce_core::Error::from)?;
            Ok(count)
        })
        .await
        .expect("count cards");
    assert_eq!(stored, 0, "the refused batch wrote nothing");
    server.abort();
}
