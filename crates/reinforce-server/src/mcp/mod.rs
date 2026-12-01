//! Built-in MCP server.
//!
//! Every write tool submits as `Actor::Agent { name }` through the same domain
//! core the HTTP API uses; tools never re-implement permission or validation
//! rules. Review, publish and withdrawal are separate tools with their own
//! capability checks, and a token can never approve its own work. The stdio
//! transport acts as the local owner, while every Streamable HTTP request is
//! authorized against its own bearer token and carries that token's policy into
//! each call. The HTTP transport keeps no session: a request may land on any
//! instance behind a load balancer, so every call is answered on its own.

use std::path::PathBuf;
use std::str::FromStr;

use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use reinforce_core::EdgeEndpoint;
use reinforce_core::access::AccessPolicy;
use reinforce_core::proposal::{BatchOperation, OperationKind};
use reinforce_core::validation::Actor;
use rmcp::handler::server::tool::ToolRouter;
use rmcp::model::{CallToolResult, ContentBlock, Extensions};
use rmcp::service::ServiceExt;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use rmcp::{ErrorData, ServerHandler, tool_handler};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::auth::resolve_bearer_policy;
use crate::config::{AuthMode, McpArgs, ServeArgs};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

mod read;
mod review;
mod schema;
mod write;

/// Request body allowance for `/mcp`. An 8 MiB inline upload arrives as roughly
/// 10.7 MiB of base64 plus its JSON envelope, so the framework default of 4 MiB
/// would truncate a payload the tool documents as supported.
const MAX_MCP_BODY_BYTES: usize = 16 * 1024 * 1024;

pub use read::{
    CardGetParams, CardSearchParams, ContentAuditParams, ExamSetGetParams, ExamSetListParams,
    GraphParams, NoteGetParams, NoteListParams, ProposalGetParams, ProposalListParams,
    QuestionFindSimilarParams, QuestionGetParams, QuestionGroupGetParams, QuestionListParams,
    ResourceContentParams, ResourceListParams, ResourcePageParams, SchemaGetParams, StudyDueParams,
    StudyHistoryParams, SubjectGroupListParams, WeaknessParams,
};
pub use review::{ProposalApproveParams, ProposalPublishParams, ProposalRejectParams};
pub use write::{
    BatchLine, EntityPatchParams, ProposalReviseParams, ProposalWithdrawParams,
    ResourceUploadBeginParams, ResourceUploadParams, SubmitBatchParams, ValidateBatchParams,
};

#[derive(Debug, Clone)]
struct McpAuth {
    agent_name: String,
    token_id: Option<String>,
    policy: AccessPolicy,
}

#[derive(Clone)]
pub struct McpServer {
    state: AppState,
    agent_name: String,
}

impl McpServer {
    pub fn new(state: AppState, agent_name: String) -> Self {
        Self { state, agent_name }
    }

    fn auth_from_extensions(&self, extensions: &Extensions) -> McpAuth {
        extensions
            .get::<axum::http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<McpAuth>())
            .cloned()
            .unwrap_or_else(|| McpAuth {
                agent_name: self.agent_name.clone(),
                token_id: None,
                policy: AccessPolicy::owner(self.state.owner_id.clone()),
            })
    }

    fn actor_from_auth(auth: &McpAuth) -> Actor {
        Actor::Agent {
            name: auth.agent_name.clone(),
        }
    }

    fn token_identity(auth: &McpAuth) -> Option<reinforce_core::AgentTokenIdentity> {
        auth.token_id
            .as_ref()
            .map(|token_id| reinforce_core::AgentTokenIdentity {
                token_id: token_id.clone(),
                name: auth.agent_name.clone(),
            })
    }

    /// The URL prefix an agent can use to redeem an upload ticket. The HTTP
    /// transport sees the request headers; stdio callers get a relative path.
    ///
    /// An absolute URL is only returned for a transport that will not leak the
    /// bearer token: `https` always, and plain `http` only towards a loopback
    /// host. An unknown `x-forwarded-proto` or a public host behind cleartext
    /// yields `None`, so the caller keeps the relative `upload_path` instead of
    /// being told to send credentials over plain HTTP.
    fn request_origin(extensions: &Extensions) -> Option<String> {
        let parts = extensions.get::<axum::http::request::Parts>()?;
        let host = parts
            .headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|host| !host.is_empty())?;
        let scheme = match parts
            .headers
            .get("x-forwarded-proto")
            .and_then(|value| value.to_str().ok())
        {
            Some(value) => {
                let scheme = value
                    .split(',')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                match scheme.as_str() {
                    "http" | "https" => scheme,
                    _ => return None,
                }
            }
            None => "http".to_owned(),
        };
        if scheme == "http" && !crate::guard::is_local_hostname(crate::guard::hostname(host)) {
            return None;
        }
        Some(format!("{scheme}://{host}"))
    }

    /// Combines every tool group into one router and rewrites each advertised
    /// input schema for clients that cannot read the draft `schemars` emits.
    fn tools() -> ToolRouter<McpServer> {
        let mut router = McpServer::tool_router_read()
            + McpServer::tool_router_write()
            + McpServer::tool_router_review();
        for route in router.map.values_mut() {
            let input_schema = Arc::make_mut(&mut route.attr.input_schema);
            *input_schema = schema::normalize(std::mem::take(input_schema));
        }
        router
    }
}

/// Shared helpers used by every tool group.
pub(crate) mod support {
    use super::*;

    pub fn endpoint_is_visible(
        connection: &rusqlite::Connection,
        endpoint: &EdgeEndpoint,
        policy: &AccessPolicy,
    ) -> ApiResult<bool> {
        match endpoint {
            EdgeEndpoint::Card { id } => Ok(reinforce_core::content_store::get_knowledge_card(
                connection, id,
            )?
            .is_some_and(|card| policy.can_read_card_status(&card.subject, card.status))),
            EdgeEndpoint::Question { id } | EdgeEndpoint::Option { id, .. } => Ok(
                reinforce_core::content_store::get_question_card(connection, id)?
                    .is_some_and(|card| policy.can_read_card_status(&card.subject, card.status)),
            ),
        }
    }

    pub fn limit_or(value: Option<usize>, default: usize, max: usize) -> usize {
        value.unwrap_or(default).clamp(1, max)
    }

    pub fn offset_or(value: Option<usize>) -> usize {
        value.unwrap_or(0)
    }

    pub fn success(value: Value) -> Result<CallToolResult, ErrorData> {
        let mut result = CallToolResult::success(vec![ContentBlock::json(&value)?]);
        result.structured_content = Some(value);
        Ok(result)
    }

    pub fn tool_error(value: Value) -> Result<CallToolResult, ErrorData> {
        let mut result = CallToolResult::error(vec![ContentBlock::json(&value)?]);
        result.structured_content = Some(value);
        Ok(result)
    }

    pub fn mcp_error(error: ApiError) -> ErrorData {
        ErrorData::internal_error(error.message, error.details)
    }

    /// A single response for "you may not see this" and "this does not exist",
    /// so a tool can never disclose a proposal or entity the caller cannot read.
    pub fn hidden(entity: &str) -> ErrorData {
        mcp_error(ApiError::not_found(entity))
    }

    pub fn parse_id<T: FromStr>(value: &str, field: &str) -> Result<T, ErrorData>
    where
        T::Err: std::fmt::Display,
    {
        value
            .parse::<T>()
            .map_err(|error| ErrorData::invalid_params(format!("invalid {field}: {error}"), None))
    }

    pub fn parse_timestamp(
        value: &str,
        field: &str,
    ) -> Result<reinforce_core::Timestamp, ErrorData> {
        value
            .parse::<reinforce_core::Timestamp>()
            .map_err(|error| ErrorData::invalid_params(format!("invalid {field}: {error}"), None))
    }

    pub fn batch_lines_to_operations(
        lines: Vec<BatchLine>,
    ) -> Result<Vec<BatchOperation>, ErrorData> {
        lines
            .into_iter()
            .map(|line| {
                let kind =
                    serde_json::from_value::<OperationKind>(json!(line.op)).map_err(|_| {
                        ErrorData::invalid_params(
                            format!("unknown operation {}", line.op),
                            Some(json!({ "op": line.op })),
                        )
                    })?;
                Ok(BatchOperation::new(kind, line.temp_ref, line.data))
            })
            .collect()
    }

    /// Validation errors reported as a tool error, matching the submit path so
    /// an agent can fix a batch in one round trip.
    pub fn validation_failed(
        report: reinforce_core::ValidationReport,
    ) -> Result<CallToolResult, ErrorData> {
        tool_error(json!({
            "error": "validation_failed",
            "errors": report.errors,
        }))
    }
}

#[tool_handler(
    router = Self::tools(),
    name = "reinforce",
    instructions = "Reinforce is an AI-authored, human-reviewed study platform. Start with schema_get for entity fields, block types, question types and validated examples, then read with subject_group_list, note_list, exam_set_list, question_list, resource_list, card_search and question_find_similar, and fetch full entities with note_get, card_get, question_get, exam_set_get, question_group_get, resource_read_page, resource_read_content, card_get_graph, study_weakness_report, study_history or study_due_list. Upload files first: resource_upload_begin returns a one-time URL for a large file, resource_upload accepts a small base64 payload. All writes go through proposal_submit_batch as ordered operations (op: resource | anchor | knowledge_card | note | exam_set | question_group | question_card | edge) containing complete entity snapshots; proposal_validate is the same gate without writing, entity_patch reads an existing entity and submits only the changed fields, and proposal_revise replaces an owned pending proposal. Use unique $alias strings in temp_ref and reference them across operations; permanent UUIDv7 ids are assigned on commit. Your token carries an explicit capability set (read, propose, upload, publish, study, review) intersected with your live account role and subject grants. Image material must really exist: a batch may only reference image resources whose bytes were uploaded, and human/offline imports are unaffected. Own pending proposals can be withdrawn; review permission allows proposal_approve or proposal_reject with the current updated_at, and review must never approve your own token's work. proposal_publish applies an owned pending proposal directly only when review is disabled and the token holds publish plus reviewer rights. NotOwned, Ineligible and Conflict are reported without payload content. If a proposal is rejected, inspect feedback via proposal_list(status='rejected') and proposal_get, then revise or submit a corrected batch."
)]
impl ServerHandler for McpServer {}

pub async fn run_stdio(args: McpArgs) -> ApiResult<()> {
    let config = ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 3000,
        db: args.db,
        blobs: args.blobs,
        fonts: PathBuf::from("./fonts"),
        auth: AuthMode::Single,
        demo: false,
    };
    let state = AppState::open(&config).await?;
    let service = McpServer::new(state, args.agent_name)
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await
        .map_err(|error| ApiError::internal(format!("MCP handshake failed: {error}")))?;
    service
        .waiting()
        .await
        .map_err(|error| ApiError::internal(format!("MCP transport stopped: {error}")))
        .map(|_| ())
}

pub fn http_router(state: AppState) -> axum::Router<AppState> {
    // Invite mode resolves each request to its own bearer token below, so every
    // call sees that token's capabilities and grants. The shared identity here
    // is only the fallback for single mode, where the loopback caller is the
    // owner and no token exists.
    let server = McpServer::new(state.clone(), "mcp-http".to_owned());
    let allowed_hosts = [
        state.bind_host.clone(),
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
    ];
    let config = StreamableHttpServerConfig::default()
        // The transport is stateless: every request carries its own bearer and
        // is answered on its own, so no session state is kept between calls.
        // A cloud proxy may reach a different instance per request, and a
        // session-bound transport would answer 404 there.
        .with_legacy_session_mode(false)
        .with_json_response(true)
        // With no session there is no standalone SSE stream to prime, but a
        // handler that emits a notification before its reply still falls back
        // to SSE; keep that fallback free of the empty priming frame strict
        // clients mistake for the response.
        .with_sse_retry(None)
        .with_max_request_body_bytes(MAX_MCP_BODY_BYTES);
    // Single mode has no login, so DNS-rebinding protection stays on. Invite
    // mode authorizes every call with a bearer token and is usually served
    // behind a reverse proxy under a public hostname, so the Host check is off.
    let config = match state.auth_mode {
        AuthMode::Single => config.with_allowed_hosts(allowed_hosts),
        AuthMode::Invite => config.disable_allowed_hosts(),
    };
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );

    axum::Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn_with_state(
            state,
            require_agent_token,
        ))
}

async fn require_agent_token(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    if state.auth_mode != AuthMode::Invite {
        return next.run(request).await;
    }

    // Session termination is a DELETE with the session id. Some clients,
    // including the Gemini custom MCP connector, omit the bearer token on this
    // request even though every POST carries it. A stateless transport answers
    // DELETE with 405 because there is no session to end, so allowing it here
    // keeps an unsolicited termination from turning into a 401; tool calls
    // still require a bearer below.
    if request.method().as_str() == "DELETE" && request.headers().contains_key("mcp-session-id") {
        return next.run(request).await;
    }

    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .filter(|token| !token.is_empty())
        .map(str::to_owned);
    let Some(token) = token else {
        return crate::routes::oauth::unauthorized_response(&state, request.headers());
    };
    let resolved = state
        .with_db(move |database| resolve_bearer_policy(database.connection(), &token))
        .await;
    match resolved {
        Ok(Some((identity, policy))) => {
            request.extensions_mut().insert(McpAuth {
                agent_name: identity.name,
                token_id: Some(identity.token_id),
                policy,
            });
            next.run(request).await
        }
        Ok(None) => crate::routes::oauth::unauthorized_response(&state, request.headers()),
        Err(error) => error.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_schemas_expose_descriptions_and_required_fields() {
        let tools = McpServer::tools();
        let tools = tools.list_all();
        assert_eq!(tools.len(), 32);
        let submit = tools
            .iter()
            .find(|tool| tool.name == "proposal_submit_batch")
            .expect("submit tool");
        assert!(
            submit
                .description
                .as_deref()
                .is_some_and(|text| text.contains("agent proposal"))
        );
        let schema = submit
            .input_schema
            .get("properties")
            .and_then(Value::as_object);
        assert!(schema.is_some_and(|fields| fields.contains_key("operations")));
        let required = submit
            .input_schema
            .get("required")
            .and_then(Value::as_array);
        assert!(required.is_some_and(|fields| fields.iter().any(|v| v == "operations")));
    }

    /// Fails on any node a client's schema reader would choke on: an array
    /// `type`, a `format` naming a Rust number type, or a draft keyword such as
    /// `$schema`, `$defs`, `$ref` and `additionalProperties`.
    fn assert_schema_is_plain(tool: &str, path: &str, node: &Value) {
        let Some(fields) = node.as_object() else {
            panic!("{tool}{path} is not a schema object: {node}");
        };
        for keyword in ["$schema", "$defs", "$ref", "additionalProperties"] {
            assert!(
                fields.get(keyword).is_none(),
                "{tool}{path} keeps {keyword}: {node}"
            );
        }
        if let Some(format) = fields.get("format").and_then(Value::as_str) {
            assert!(
                !schema::NON_STANDARD_FORMATS.contains(&format),
                "{tool}{path} uses the non-standard format {format}"
            );
        }
        let Some(kind) = fields.get("type").and_then(Value::as_str) else {
            panic!("{tool}{path} has no single string type: {node}");
        };
        assert!(!kind.is_empty(), "{tool}{path} has an empty type");
        if let Some(properties) = fields.get("properties") {
            let properties = properties
                .as_object()
                .unwrap_or_else(|| panic!("{tool}{path} properties is not an object"));
            assert!(
                !properties.is_empty(),
                "{tool}{path} declares an empty property set"
            );
            for (name, property) in properties {
                assert_schema_is_plain(tool, &format!("{path}.{name}"), property);
            }
        }
        if let Some(items) = fields.get("items") {
            assert_schema_is_plain(tool, &format!("{path}.items"), items);
        }
    }

    #[test]
    fn tool_input_schemas_are_plain_object_schemas() {
        let tools = McpServer::tools().list_all();
        assert_eq!(tools.len(), 32);
        for tool in &tools {
            let name = tool.name.as_ref();
            assert_eq!(
                tool.input_schema.get("type").and_then(Value::as_str),
                Some("object"),
                "{name} must declare an object root"
            );
            assert_schema_is_plain(name, "", &Value::Object(tool.input_schema.as_ref().clone()));
        }
    }

    #[test]
    fn free_form_payload_fields_declare_an_object_type() {
        let tools = McpServer::tools().list_all();
        let schema_of = |name: &str| {
            tools
                .iter()
                .find(|tool| tool.name == name)
                .unwrap_or_else(|| panic!("missing tool {name}"))
        };

        // entity_patch forwards the changed fields of a whole snapshot, so the
        // field itself carries prose but no type of its own.
        let patch = &schema_of("entity_patch").input_schema["properties"]["patch"];
        assert_eq!(patch["type"], "object");
        assert!(patch.get("description").is_some());

        // The same applies to a batch line's entity snapshot.
        let line =
            &schema_of("proposal_submit_batch").input_schema["properties"]["operations"]["items"];
        assert_eq!(line["type"], "object");
        assert_eq!(line["properties"]["data"]["type"], "object");
        assert_eq!(line["properties"]["op"]["type"], "string");
        assert_eq!(line["properties"]["temp_ref"]["type"], "string");
    }

    #[test]
    fn every_documented_tool_is_registered() {
        let tools = McpServer::tools().list_all();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        for expected in [
            "resource_upload",
            "resource_upload_begin",
            "resource_read_content",
            "schema_get",
            "proposal_validate",
            "question_list",
            "exam_set_get",
            "question_group_get",
            "question_find_similar",
            "proposal_withdraw",
            "proposal_revise",
            "entity_patch",
            "content_audit",
            "proposal_publish",
            "proposal_approve",
            "proposal_reject",
            "study_history",
            "study_due_list",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
    }

    #[test]
    fn batch_lines_reject_unknown_operations() {
        let lines = vec![BatchLine {
            op: "flashcard".to_owned(),
            temp_ref: None,
            data: json!({"id": "x"}),
        }];
        assert!(support::batch_lines_to_operations(lines).is_err());
    }

    fn origin(host: &str, forwarded: Option<&str>) -> Option<String> {
        let builder = axum::http::Request::builder()
            .uri("/mcp")
            .header(header::HOST, host);
        let builder = match forwarded {
            Some(scheme) => builder.header("x-forwarded-proto", scheme),
            None => builder,
        };
        let (parts, ()) = builder.body(()).expect("build request").into_parts();
        let mut extensions = Extensions::new();
        extensions.insert(parts);
        McpServer::request_origin(&extensions)
    }

    #[test]
    fn upload_urls_stay_relative_when_the_transport_is_not_trusted() {
        // A public host without TLS must never receive an absolute URL: the
        // agent would send its bearer token in cleartext.
        assert_eq!(origin("reinforce.example.org", None), None);
        assert_eq!(origin("reinforce.example.org", Some("http")), None);
        // Only http and https are accepted at all.
        assert_eq!(origin("reinforce.example.org", Some("ftp")), None);
        assert_eq!(origin("127.0.0.1:3000", Some("gopher")), None);
        // TLS on a public host is fine, including a proxy list.
        assert_eq!(
            origin("reinforce.example.org", Some("https")),
            Some("https://reinforce.example.org".to_owned())
        );
        assert_eq!(
            origin("reinforce.example.org", Some("https, http")),
            Some("https://reinforce.example.org".to_owned())
        );
    }

    #[test]
    fn upload_urls_are_absolute_for_loopback_http() {
        for host in [
            "127.0.0.1:3000",
            "localhost:2486",
            "[::1]:3000",
            "127.0.0.2",
        ] {
            assert_eq!(
                origin(host, None),
                Some(format!("http://{host}")),
                "{host} is loopback"
            );
        }
    }
}
