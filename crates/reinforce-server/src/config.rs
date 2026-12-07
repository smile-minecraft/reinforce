use std::net::IpAddr;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AuthMode {
    Single,
    Invite,
}

impl AuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Invite => "invite",
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "reinforce", version = reinforce_core::VERSION)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Serve(ServeCommand),
    Mcp(McpArgs),
    Check(CheckArgs),
    Import(ImportArgs),
    Export(ExportArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    Pdf,
    Markdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportPreset {
    Standard,
    #[value(name = "goodnotes")]
    GoodNotes,
    Worksheet,
}

#[derive(Debug, Clone, Args)]
#[command(group(
    ArgGroup::new("scope")
        .required(true)
        .args(["note", "subject", "weakness_threshold"]),
))]
pub struct ExportArgs {
    #[arg(long, value_enum)]
    pub format: ExportFormat,
    #[arg(long, value_enum)]
    pub preset: Option<ExportPreset>,
    #[arg(long)]
    pub out: std::path::PathBuf,
    #[arg(long, group = "scope")]
    pub note: Option<String>,
    #[arg(long, group = "scope")]
    pub subject: Option<String>,
    #[arg(long, group = "scope")]
    pub weakness_threshold: Option<f64>,
    #[arg(long, default_value = "./reinforce.db")]
    pub db: std::path::PathBuf,
    #[arg(long, default_value = "./blobs")]
    pub blobs: std::path::PathBuf,
    #[arg(long, default_value = "./fonts")]
    pub fonts: std::path::PathBuf,
    #[arg(long)]
    pub web_base_url: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct McpArgs {
    #[arg(long, default_value = "./reinforce.db")]
    pub db: std::path::PathBuf,
    #[arg(long, default_value = "./blobs")]
    pub blobs: std::path::PathBuf,
    #[arg(long, default_value = "reinforce-agent")]
    pub agent_name: String,
}

#[derive(Debug, Clone, Args)]
pub struct CheckArgs {
    #[arg(long, default_value = "./reinforce.db")]
    pub db: std::path::PathBuf,
}

#[derive(Debug, Clone, Args)]
pub struct ServeCommand {
    #[command(flatten)]
    pub base: ServeArgs,
    #[command(flatten)]
    pub oauth: OAuthServeArgs,
}

/// OAuth settings layered on the `serve` command.
///
/// They live beside [`ServeArgs`] because the base arguments are also built
/// directly by the stdio transport and by tests, which never serve HTTP.
#[derive(Debug, Clone, Args)]
pub struct OAuthServeArgs {
    /// Public base URL clients use to reach this server, such as
    /// `https://reinforce.example.org`. When unset the server derives the URL
    /// from the request's `X-Forwarded-Proto` and `Host` headers.
    #[arg(long, env = "REINFORCE_PUBLIC_URL")]
    pub public_url: Option<String>,
    /// Whether RFC 7591 dynamic client registration stays open. Pre-registered
    /// clients keep working either way.
    #[arg(
        long,
        env = "REINFORCE_OAUTH_DCR",
        default_value_t = true,
        action = clap::ArgAction::Set
    )]
    pub oauth_dcr: bool,
    /// Trust `X-Forwarded-For` and `X-Forwarded-Proto` from a reverse proxy in
    /// front of this server. Enable it only when every request reaches the
    /// server through that proxy, because the headers are otherwise
    /// client-controlled. It also marks forwarded HTTPS requests as secure so
    /// session cookies get the `Secure` flag.
    #[arg(
        long,
        env = "REINFORCE_TRUST_PROXY",
        default_value_t = false,
        action = clap::ArgAction::Set
    )]
    pub trust_proxy: bool,
}

impl Default for OAuthServeArgs {
    fn default() -> Self {
        Self {
            public_url: None,
            oauth_dcr: true,
            trust_proxy: false,
        }
    }
}

impl OAuthServeArgs {
    /// Rejects a public URL that is not an absolute HTTP(S) origin, and trims a
    /// trailing slash so every endpoint can append its own path.
    pub fn validate(&self) -> ApiResult<Option<String>> {
        let Some(raw) = &self.public_url else {
            return Ok(None);
        };
        let trimmed = raw.trim().trim_end_matches('/');
        let Some((scheme, rest)) = trimmed.split_once("://") else {
            return Err(ApiError::bad_request(
                "public_url",
                "must be an absolute http:// or https:// URL",
            ));
        };
        if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
            || rest.is_empty()
            || rest.contains(char::is_whitespace)
            || rest.contains('?')
            || rest.contains('#')
        {
            return Err(ApiError::bad_request(
                "public_url",
                "must be an absolute http:// or https:// URL without a query or fragment",
            ));
        }
        Ok(Some(trimmed.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ImportMode {
    Staging,
    Owner,
}

#[derive(Debug, Clone, Args)]
pub struct ImportArgs {
    /// A bundle.jsonl file or a directory containing bundle.jsonl and assets/.
    pub bundle: std::path::PathBuf,
    #[arg(long, default_value = "./reinforce.db")]
    pub db: std::path::PathBuf,
    #[arg(long, default_value = "./blobs")]
    pub blobs: std::path::PathBuf,
    #[arg(long, value_enum, default_value_t = ImportMode::Staging)]
    pub mode: ImportMode,
}

#[derive(Debug, Clone, Args)]
pub struct ServeArgs {
    #[arg(long, env = "REINFORCE_HOST", default_value = "127.0.0.1")]
    pub host: String,
    #[arg(long, env = "REINFORCE_PORT", default_value_t = 2486)]
    pub port: u16,
    #[arg(long, env = "REINFORCE_DB", default_value = "./reinforce.db")]
    pub db: std::path::PathBuf,
    #[arg(long, env = "REINFORCE_BLOBS", default_value = "./blobs")]
    pub blobs: std::path::PathBuf,
    #[arg(long, env = "REINFORCE_FONTS", default_value = "./fonts")]
    pub fonts: std::path::PathBuf,
    #[arg(long, env = "REINFORCE_AUTH", value_enum, default_value_t = AuthMode::Single)]
    pub auth: AuthMode,
    #[arg(long, env = "REINFORCE_DEMO")]
    pub demo: bool,
}

impl ServeArgs {
    pub fn validate(&self) -> ApiResult<IpAddr> {
        let host: IpAddr = self
            .host
            .parse()
            .map_err(|_| ApiError::bad_request("host", "not a valid IP address"))?;
        if self.auth == AuthMode::Single && !host.is_loopback() {
            tracing::warn!(
                "single-auth mode has no login wall; binding to {} exposes all data to the network",
                host
            );
        }
        Ok(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_accepts_spec_preset_names() {
        for (name, expected) in [
            ("standard", ExportPreset::Standard),
            ("goodnotes", ExportPreset::GoodNotes),
            ("worksheet", ExportPreset::Worksheet),
        ] {
            let cli = Cli::try_parse_from([
                "reinforce",
                "export",
                "--format",
                "pdf",
                "--preset",
                name,
                "--subject",
                "physics",
                "--out",
                "out.pdf",
            ])
            .unwrap_or_else(|error| panic!("preset {name} should parse: {error}"));
            let Command::Export(args) = cli.command else {
                panic!("expected export command");
            };
            assert_eq!(args.preset, Some(expected));
        }
    }

    #[test]
    fn cli_rejects_unknown_preset_names() {
        let result = Cli::try_parse_from([
            "reinforce",
            "export",
            "--format",
            "pdf",
            "--preset",
            "good-notes",
            "--subject",
            "physics",
            "--out",
            "out.pdf",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn serve_args_declare_expected_env_vars() {
        use clap::CommandFactory;
        use std::ffi::OsStr;

        let cmd = Cli::command();
        let serve = cmd
            .find_subcommand("serve")
            .expect("serve subcommand should exist");

        for (arg_id, expected_env) in [
            ("host", "REINFORCE_HOST"),
            ("port", "REINFORCE_PORT"),
            ("db", "REINFORCE_DB"),
            ("blobs", "REINFORCE_BLOBS"),
            ("fonts", "REINFORCE_FONTS"),
            ("auth", "REINFORCE_AUTH"),
            ("demo", "REINFORCE_DEMO"),
            ("public_url", "REINFORCE_PUBLIC_URL"),
            ("oauth_dcr", "REINFORCE_OAUTH_DCR"),
            ("trust_proxy", "REINFORCE_TRUST_PROXY"),
        ] {
            let arg = serve
                .get_arguments()
                .find(|candidate| candidate.get_id() == arg_id)
                .unwrap_or_else(|| panic!("serve arg {arg_id} should exist"));
            assert_eq!(
                arg.get_env(),
                Some(OsStr::new(expected_env)),
                "serve arg {arg_id} should map to {expected_env}"
            );
        }
    }

    #[test]
    fn serve_args_parse_from_env_vars_and_allow_cli_override() {
        const CHILD_GUARD: &str = "REINFORCE_CONFIG_ENV_TEST_CHILD";

        if std::env::var_os(CHILD_GUARD).is_none() {
            let exe = std::env::current_exe().expect("current test binary path");
            let output = std::process::Command::new(exe)
                .arg("--exact")
                .arg("config::tests::serve_args_parse_from_env_vars_and_allow_cli_override")
                .arg("--nocapture")
                .env(CHILD_GUARD, "1")
                .env("REINFORCE_HOST", "0.0.0.0")
                .env("REINFORCE_PORT", "8080")
                .env("REINFORCE_DB", "/data/reinforce.db")
                .env("REINFORCE_BLOBS", "/data/blobs")
                .env("REINFORCE_FONTS", "/data/fonts")
                .env("REINFORCE_AUTH", "invite")
                .env("REINFORCE_DEMO", "true")
                .env("REINFORCE_PUBLIC_URL", "https://reinforce.example.org/")
                .env("REINFORCE_OAUTH_DCR", "false")
                .env("REINFORCE_TRUST_PROXY", "true")
                .output()
                .expect("spawn isolated env test process");
            assert!(
                output.status.success(),
                "child env test failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        let cli = Cli::try_parse_from(["reinforce", "serve"])
            .expect("serve should parse from REINFORCE_* env vars");
        let Command::Serve(command) = cli.command else {
            panic!("expected serve command");
        };
        let args = command.base;
        assert_eq!(args.host, "0.0.0.0");
        assert_eq!(args.port, 8080);
        assert_eq!(args.db, std::path::PathBuf::from("/data/reinforce.db"));
        assert_eq!(args.blobs, std::path::PathBuf::from("/data/blobs"));
        assert_eq!(args.fonts, std::path::PathBuf::from("/data/fonts"));
        assert_eq!(args.auth, AuthMode::Invite);
        assert!(args.demo);
        assert_eq!(
            command.oauth.validate().expect("valid public url"),
            Some("https://reinforce.example.org".to_owned())
        );
        assert!(!command.oauth.oauth_dcr);
        assert!(command.oauth.trust_proxy);

        let overridden = Cli::try_parse_from([
            "reinforce",
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "9090",
            "--auth",
            "single",
            "--public-url",
            "http://localhost:2486",
            "--oauth-dcr",
            "true",
            "--trust-proxy",
            "false",
        ])
        .expect("CLI flags should override REINFORCE_* env vars");
        let Command::Serve(command) = overridden.command else {
            panic!("expected serve command");
        };
        let args = command.base;
        assert_eq!(args.host, "127.0.0.1");
        assert_eq!(args.port, 9090);
        assert_eq!(args.auth, AuthMode::Single);
        assert_eq!(args.db, std::path::PathBuf::from("/data/reinforce.db"));
        assert_eq!(
            command.oauth.validate().expect("valid public url"),
            Some("http://localhost:2486".to_owned())
        );
        assert!(command.oauth.oauth_dcr);
        assert!(!command.oauth.trust_proxy);
    }

    #[test]
    fn oauth_defaults_enable_dcr_and_derive_the_public_url() {
        let defaults = OAuthServeArgs::default();
        assert!(defaults.oauth_dcr);
        assert!(!defaults.trust_proxy);
        assert!(defaults.validate().expect("no public url").is_none());

        for invalid in [
            "reinforce.example.org",
            "ftp://reinforce.example.org",
            "https://",
            "https://reinforce.example.org/path?x=1",
            "https://reinforce.example.org/#fragment",
        ] {
            let args = OAuthServeArgs {
                public_url: Some(invalid.to_owned()),
                oauth_dcr: true,
                trust_proxy: false,
            };
            assert!(args.validate().is_err(), "{invalid} must be rejected");
        }
    }
}
