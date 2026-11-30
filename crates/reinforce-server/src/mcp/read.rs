//! Read-only MCP tools.
//!
//! Every tool applies the same visibility rules as the HTTP API: content is
//! filtered by subject/status through `AccessPolicy`, restricted resources need
//! preview access, and study tools only ever read the token holder's own data.

use std::str::FromStr;

use base64::Engine;
use reinforce_core::content::collect_outline_card_ids;
use reinforce_core::db::quiz as quiz_store;
use reinforce_core::db::search::SearchHit;
use reinforce_core::primitives::{
    AnswerSourceKind, CardStatus, ProposalStatus, QuestionCardId, ResourceKind,
};
use reinforce_core::proposal::batch_from_proposal;
use reinforce_core::weakness::build_report;
use reinforce_core::{
    EdgeEndpoint, KnowledgeCardId, NoteId, ProposalId, ResourceId, Timestamp, UserId, content_store,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Extensions};
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::McpServer;
use super::support::{endpoint_is_visible, limit_or, mcp_error, offset_or, parse_id, success};
use crate::error::ApiError;
use crate::upload::{MAX_IMAGE_CONTENT_BYTES, read_blob_limited, sniff_mime};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourceListParams {
    /// Optional media kind: pdf, image, audio, video, transcript or web.
    pub kind: Option<String>,
    /// Maximum number of resources to return, from 1 to 200 (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourcePageParams {
    /// UUIDv7 of the resource to inspect.
    pub resource_id: String,
    /// Page number to inspect. PDF anchors with a matching page are returned.
    pub page: i64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourceContentParams {
    /// UUIDv7 of the image resource whose bytes should be returned.
    pub resource_id: String,
    /// Optional byte cap for the returned file (default and maximum 8 MiB).
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CardSearchParams {
    /// Free-text query matched against card topics and block text.
    pub q: String,
    /// Maximum number of hits, from 1 to 200 (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CardGetParams {
    /// UUIDv7 of the knowledge card to fetch.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct QuestionGetParams {
    /// UUIDv7 of the question card to fetch.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct QuestionListParams {
    /// Optional subject filter.
    pub subject: Option<String>,
    /// Optional card status filter: draft, staging, published or archived.
    pub status: Option<String>,
    /// Optional exam set filter.
    pub exam_set_id: Option<String>,
    /// Optional question group filter.
    pub question_group_id: Option<String>,
    /// Optional topic filter matched against the card topics.
    pub topic: Option<String>,
    /// Maximum number of questions to return, from 1 to 200 (default 50).
    pub limit: Option<usize>,
    /// Number of visible matches to skip, for paging.
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct QuestionFindSimilarParams {
    /// UUIDv7 of a question card to find neighbours for.
    pub question_id: Option<String>,
    /// Free text to search instead of a stored question (at least 3 characters).
    pub text: Option<String>,
    /// Optional subject filter.
    pub subject: Option<String>,
    /// Maximum number of matches, from 1 to 50 (default 10).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NoteListParams {
    /// Optional subject filter.
    pub subject: Option<String>,
    /// Optional card status filter: draft, published or archived.
    pub status: Option<String>,
    /// Maximum number of notes to return, from 1 to 200 (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NoteGetParams {
    /// UUIDv7 of the note to fetch along with its outline cards.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExamSetListParams {
    /// Optional subject filter.
    pub subject: Option<String>,
    /// Maximum number of exam sets to return, from 1 to 200 (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExamSetGetParams {
    /// UUIDv7 of the exam set to fetch.
    pub id: String,
    /// Maximum number of question summaries, from 1 to 500 (default 200).
    pub question_limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct QuestionGroupGetParams {
    /// UUIDv7 of the question group to fetch.
    pub id: String,
    /// Maximum number of question summaries, from 1 to 500 (default 200).
    pub question_limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct SubjectGroupListParams {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GraphParams {
    /// Endpoint kind: card, question or option.
    pub kind: String,
    /// UUIDv7 of the endpoint entity.
    pub id: String,
    /// Traversal depth, capped at 16 (default 1).
    pub depth: Option<u32>,
    /// Required option key when kind is option.
    pub key: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WeaknessParams {
    /// User id for the study store; defaults to the token holder.
    pub user_id: Option<String>,
    /// Maximum number of weak items per category, from 1 to 500 (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StudyHistoryParams {
    /// Optional subject filter.
    pub subject: Option<String>,
    /// Optional question card filter.
    pub card_id: Option<String>,
    /// Maximum number of attempts to return, from 1 to 200 (default 50).
    pub limit: Option<usize>,
    /// Number of attempts to skip, for paging.
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StudyDueParams {
    /// Optional subject filter.
    pub subject: Option<String>,
    /// How many never-seen questions to include, from 0 to 100 (default 20).
    pub new_card_limit: Option<usize>,
    /// Maximum number of questions to return, from 1 to 200 (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ContentAuditParams {
    /// Optional subject filter.
    pub subject: Option<String>,
    /// Maximum number of issues to return, from 1 to 500 (default 100).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct SchemaGetParams {
    /// Optional section: all, operations, blocks, questions or rules (default all).
    pub section: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalListParams {
    /// Proposal status: pending, approved or rejected (default pending).
    pub status: Option<String>,
    /// Maximum number of proposals to return, from 1 to 200 (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalGetParams {
    /// UUIDv7 of the proposal; rejected proposals include their review note.
    pub id: String,
}

fn option_subject(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// Readable subjects for a caller, or `None` when every subject is readable.
fn scoped_subjects(policy: &reinforce_core::access::AccessPolicy) -> Option<Vec<String>> {
    if policy.has_unrestricted_subject_read() {
        return None;
    }
    let mut subjects: Vec<String> = policy
        .subject_roles
        .iter()
        .filter(|(_, role)| **role >= reinforce_core::auth::Role::Member)
        .map(|(subject, _)| subject.clone())
        .collect();
    if let Some(allowed) = policy
        .token_restriction
        .as_ref()
        .and_then(|restriction| restriction.allowed_subjects.as_ref())
    {
        subjects.retain(|subject| allowed.contains(subject));
    }
    subjects.sort();
    subjects.dedup();
    Some(subjects)
}

/// Lowercase word/CJK-character terms used for similarity scoring. Topics are
/// weighted by repetition only through the shared-topic bonus, so a card with
/// the same words in a different order still scores.
fn question_terms(topics: &[String], text: &str) -> std::collections::HashSet<String> {
    let mut terms = std::collections::HashSet::new();
    for topic in topics {
        for term in topic.split_whitespace() {
            let term = term.trim().to_lowercase();
            if term.chars().count() >= 2 {
                terms.insert(term);
            }
        }
    }
    for word in text.split(|character: char| !character.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        let word = word.to_lowercase();
        let count = word.chars().count();
        if count >= 3 {
            terms.insert(word);
        } else if count >= 2 && !word.is_ascii() {
            // CJK words are often two characters; keep them as terms.
            terms.insert(word);
        }
    }
    terms
}

fn question_summary(card: &reinforce_core::QuestionCard) -> Value {
    json!({
        "id": card.id,
        "exam_set_id": card.exam_set_id,
        "question_group_id": card.question_group_id,
        "question_no": card.question_no,
        "subject": card.subject,
        "topics": card.topics,
        "question_type": card.question_type,
        "grading_mode": card.grading_mode,
        "status": card.status,
        "verification": card.verification,
        "updated_at": card.updated_at,
    })
}

#[tool_router(router = tool_router_read, vis = "pub")]
impl McpServer {
    #[tool(
        description = "Describe the batch format: entity fields, block types, question types, read-only fields, rules and complete validated examples. Call this before writing a batch."
    )]
    pub async fn schema_get(
        &self,
        Parameters(params): Parameters<SchemaGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let document = reinforce_core::schema_doc::document();
        let section = params
            .section
            .unwrap_or_else(|| "all".to_owned())
            .trim()
            .to_ascii_lowercase();
        let value = match section.as_str() {
            "all" => document,
            "operations" => json!({
                "format": document["format"],
                "operations": document["operations"],
                "example_batch": document["example_batch"],
                "read_only_fields": document["read_only_fields"],
            }),
            "blocks" => json!({ "block_types": document["block_types"] }),
            "questions" | "question_types" => json!({
                "question_types": document["question_types"],
                "question_type_notes": document["question_type_notes"],
            }),
            "rules" => json!({ "rules": document["rules"] }),
            other => {
                return Err(ErrorData::invalid_params(
                    format!("unknown section {other}"),
                    Some(json!({"section": other})),
                ));
            }
        };
        success(value)
    }

    #[tool(description = "List stored resources with optional kind filter and result limit.")]
    pub async fn resource_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ResourceListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let kind = params
            .kind
            .as_deref()
            .map(ResourceKind::from_str)
            .transpose()
            .map_err(|error| ErrorData::invalid_params(format!("invalid kind: {error}"), None))?;
        let limit = limit_or(params.limit, 50, 200);
        let policy = auth.policy;
        let resources = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let ids = crate::cli::ids::<ResourceId>(connection, "resources")?;
                let mut results = Vec::new();
                for id in ids {
                    let Some(resource) = content_store::get_resource(connection, &id)? else {
                        continue;
                    };
                    if kind.is_some_and(|expected| resource.kind != expected) {
                        continue;
                    }
                    if !policy.can_preview_resource(connection, &resource.id)? {
                        continue;
                    }
                    results.push(resource);
                    if results.len() >= limit {
                        break;
                    }
                }
                Ok(results)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "resources": resources }))
    }

    #[tool(description = "Read PDF/image page metadata and source anchors. No OCR is performed.")]
    pub async fn resource_read_page(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ResourcePageParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ResourceId>(&params.resource_id, "resource_id")?;
        let page = params.page;
        let blobs = self.state.blobs.clone();
        let policy = auth.policy;
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let resource = content_store::get_resource(connection, &id)?
                    .ok_or_else(|| ApiError::not_found("resource"))?;
                if !policy.can_preview_resource(connection, &resource.id)? {
                    return Err(ApiError::forbidden(
                        "you do not have permission to preview this resource",
                    ));
                }
                let anchor_ids =
                    crate::cli::ids::<reinforce_core::AnchorId>(connection, "anchors")?;
                let mut anchors = Vec::new();
                for anchor_id in anchor_ids {
                    let Some(anchor) = content_store::get_anchor(connection, &anchor_id)? else {
                        continue;
                    };
                    if anchor.resource_id != id {
                        continue;
                    }
                    if [anchor.pdf_page, anchor.printed_page, anchor.legend_pdf_page]
                        .into_iter()
                        .flatten()
                        .any(|value| value == page)
                    {
                        anchors.push(anchor);
                    }
                }
                let hash = resource.sha256.as_str();
                let blob = blobs.join(hash.get(..2).unwrap_or("xx")).join(hash);
                let expose_path = policy.can_export_resource(resource.export_policy);
                Ok(json!({
                    "resource": resource,
                    "page": page,
                    "anchors": anchors,
                    "blob": {
                        "sha256": resource.sha256.as_str(),
                        "path": expose_path.then_some(blob.clone()),
                        "stored": blob.exists(),
                    }
                }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(
        description = "Return an image resource as MCP image content (base64 plus mime type), capped at 8 MiB. Preview permission applies."
    )]
    pub async fn resource_read_content(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ResourceContentParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ResourceId>(&params.resource_id, "resource_id")?;
        let limit = params
            .max_bytes
            .unwrap_or(MAX_IMAGE_CONTENT_BYTES)
            .clamp(1, MAX_IMAGE_CONTENT_BYTES);
        let policy = auth.policy;
        let resource = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let resource = content_store::get_resource(connection, &id)?
                    .ok_or_else(|| ApiError::not_found("resource"))?;
                if !policy.can_preview_resource(connection, &resource.id)? {
                    return Err(ApiError::not_found("resource"));
                }
                Ok(resource)
            })
            .await
            .map_err(mcp_error)?;
        if resource.kind != ResourceKind::Image {
            return Err(mcp_error(ApiError::bad_request(
                "resource_id",
                "only image resources are returned as image content; use resource_read_page for documents",
            )));
        }
        let bytes = read_blob_limited(&self.state, &resource, limit)
            .await
            .map_err(mcp_error)?;
        let mime = sniff_mime(&bytes)
            .filter(|mime| mime.starts_with("image/"))
            .unwrap_or("application/octet-stream")
            .to_owned();
        if mime == "application/octet-stream" {
            return Err(mcp_error(ApiError::bad_request(
                "resource_id",
                "the stored bytes are not a supported image format",
            )));
        }
        let meta = json!({
            "resource_id": resource.id,
            "title": resource.title,
            "sha256": resource.sha256.as_str(),
            "byte_size": resource.byte_size,
            "mime": mime,
        });
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let mut result = CallToolResult::success(vec![
            ContentBlock::image(data, mime),
            ContentBlock::json(&meta)?,
        ]);
        result.structured_content = Some(meta);
        Ok(result)
    }

    #[tool(
        description = "Search knowledge cards and question cards visible to an agent, returning ids and compact previews."
    )]
    pub async fn card_search(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<CardSearchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let term = params.q.trim().to_owned();
        if term.is_empty() {
            return Err(ErrorData::invalid_params("q cannot be empty", None));
        }
        let limit = limit_or(params.limit, 50, 200);
        let policy = auth.policy;
        let hits = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let mut results = Vec::new();
                for hit in reinforce_core::db::search::search_cards_visible(
                    connection,
                    &term,
                    limit.saturating_mul(4),
                    false,
                )? {
                    match hit {
                        SearchHit::KnowledgeCard(id) => {
                            if let Some(card) = content_store::get_knowledge_card(connection, &id)?
                                && policy.can_read_card_status(&card.subject, card.status)
                            {
                                results.push(json!({
                                    "kind": "knowledge_card",
                                    "id": id,
                                    "subject": card.subject,
                                    "title": card.title,
                                    "status": card.status,
                                }));
                            }
                        }
                        SearchHit::QuestionCard(id) => {
                            if let Some(card) = content_store::get_question_card(connection, &id)?
                                && policy.can_read_card_status(&card.subject, card.status)
                            {
                                results.push(json!({
                                    "kind": "question_card",
                                    "id": id,
                                    "subject": card.subject,
                                    "question_type": card.question_type,
                                    "status": card.status,
                                }));
                            }
                        }
                    }
                    if results.len() >= limit {
                        break;
                    }
                }
                Ok(results)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "hits": hits }))
    }

    #[tool(
        description = "Fetch a complete knowledge card by UUIDv7, including all content blocks."
    )]
    pub async fn card_get(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<CardGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<KnowledgeCardId>(&params.id, "id")?;
        let policy = auth.policy;
        let card = self
            .state
            .with_db(move |database| {
                let card = content_store::get_knowledge_card(database.connection(), &id)?
                    .ok_or_else(|| ApiError::not_found("knowledge_card"))?;
                if !policy.can_read_card_status(&card.subject, card.status) {
                    return Err(ApiError::not_found("knowledge_card"));
                }
                Ok(card)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "card": card }))
    }

    #[tool(
        description = "Fetch a complete question card by UUIDv7, including stem, options and answer."
    )]
    pub async fn question_get(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<QuestionGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<QuestionCardId>(&params.id, "id")?;
        let policy = auth.policy;
        let question = self
            .state
            .with_db(move |database| {
                let question = content_store::get_question_card(database.connection(), &id)?
                    .ok_or_else(|| ApiError::not_found("question_card"))?;
                if !policy.can_read_card_status(&question.subject, question.status) {
                    return Err(ApiError::not_found("question_card"));
                }
                Ok(question)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "question": question }))
    }

    #[tool(
        description = "List question cards with subject, status, exam set, group and topic filters. Results are visibility filtered and paged; the page size is capped at 200."
    )]
    pub async fn question_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<QuestionListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let status = params
            .status
            .as_deref()
            .map(CardStatus::from_str)
            .transpose()
            .map_err(|error| ErrorData::invalid_params(format!("invalid status: {error}"), None))?;
        let subject = option_subject(params.subject);
        let exam_set_id = params
            .exam_set_id
            .as_deref()
            .map(|value| parse_id::<reinforce_core::ExamSetId>(value, "exam_set_id"))
            .transpose()?;
        let group_id = params
            .question_group_id
            .as_deref()
            .map(|value| parse_id::<reinforce_core::QuestionGroupId>(value, "question_group_id"))
            .transpose()?;
        let topic = option_subject(params.topic);
        let limit = limit_or(params.limit, 50, 200);
        let offset = offset_or(params.offset);
        // Bounded scan: offset and visibility are applied after the SQL filter,
        // so paging never depends on how many rows the caller may not read.
        let scan = (offset + limit).saturating_add(200).min(2000);
        let policy = auth.policy;
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let mut statement = connection.prepare(
                    "SELECT id FROM question_cards
                     WHERE (?1 IS NULL OR subject = ?1)
                       AND (?2 IS NULL OR status = ?2)
                       AND (?3 IS NULL OR exam_set_id = ?3)
                       AND (?4 IS NULL OR question_group_id = ?4)
                     ORDER BY question_no IS NULL, question_no, id
                     LIMIT ?5",
                )?;
                let ids = statement
                    .query_map(
                        rusqlite::params![
                            subject,
                            status,
                            exam_set_id,
                            group_id,
                            i64::try_from(scan).unwrap_or(2000)
                        ],
                        |row| row.get::<_, QuestionCardId>(0),
                    )?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let mut visible = Vec::new();
                for id in ids {
                    let Some(card) = content_store::get_question_card(connection, &id)? else {
                        continue;
                    };
                    if !policy.can_read_card_status(&card.subject, card.status) {
                        continue;
                    }
                    if let Some(topic) = &topic
                        && !card.topics.iter().any(|value| value == topic)
                    {
                        continue;
                    }
                    visible.push(card);
                }
                let matching = visible.len();
                let page: Vec<Value> = visible
                    .into_iter()
                    .skip(offset)
                    .take(limit)
                    .map(|card| question_summary(&card))
                    .collect();
                Ok(json!({
                    "questions": page,
                    "returned": page.len(),
                    "offset": offset,
                    "matching": matching,
                    "has_more": matching > offset + page.len(),
                }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(
        description = "Find question cards similar to one stored question or to free text, using full-text matching with visibility filtering."
    )]
    pub async fn question_find_similar(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<QuestionFindSimilarParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let limit = limit_or(params.limit, 10, 50);
        let subject = option_subject(params.subject);
        let source_id = params
            .question_id
            .as_deref()
            .map(|value| parse_id::<QuestionCardId>(value, "question_id"))
            .transpose()?;
        let text = option_subject(params.text);
        if source_id.is_none()
            && text
                .as_deref()
                .is_none_or(|value| value.chars().count() < 3)
        {
            return Err(ErrorData::invalid_params(
                "provide question_id or at least three characters of text",
                None,
            ));
        }
        let policy = auth.policy.clone();
        let lookup_id = source_id.clone();
        let (source_terms, source_topics, source_subject) = self
            .state
            .with_db({
                let policy = policy.clone();
                move |database| {
                    let connection = database.connection();
                    match &lookup_id {
                        Some(id) => {
                            let card = content_store::get_question_card(connection, id)?
                                .ok_or_else(|| ApiError::not_found("question_card"))?;
                            if !policy.can_read_card_status(&card.subject, card.status) {
                                return Err(ApiError::not_found("question_card"));
                            }
                            let terms = question_terms(
                                &card.topics,
                                &reinforce_core::content::search_text_for_question_card(&card),
                            );
                            Ok((terms, card.topics.clone(), Some(card.subject.clone())))
                        }
                        None => {
                            let text = text.clone().unwrap_or_default();
                            Ok((question_terms(&[], &text), Vec::new(), None))
                        }
                    }
                }
            })
            .await
            .map_err(mcp_error)?;
        let published_only = !policy.can_submit_any_proposal() && !policy.can_review_any_proposal();
        let scan_subject = subject.clone().or(source_subject.clone());
        let source_id = source_id.clone();
        let hits = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                // Visibility is filtered in Rust, so the candidate scan is a
                // bounded slice of the readable catalogue rather than an index
                // query that could leak hidden rows through ranking.
                let mut statement = connection.prepare(
                    "SELECT id FROM question_cards
                     WHERE (?1 IS NULL OR subject = ?1)
                     ORDER BY question_no IS NULL, question_no, id
                     LIMIT 500",
                )?;
                let ids = statement
                    .query_map(rusqlite::params![scan_subject], |row| {
                        row.get::<_, QuestionCardId>(0)
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let mut scored: Vec<(f64, Value)> = Vec::new();
                for id in ids {
                    if source_id.as_ref() == Some(&id) {
                        continue;
                    }
                    let Some(card) = content_store::get_question_card(connection, &id)? else {
                        continue;
                    };
                    if !policy.can_read_card_status(&card.subject, card.status) {
                        continue;
                    }
                    if published_only && card.status != CardStatus::Published {
                        continue;
                    }
                    if let Some(subject) = &subject
                        && &card.subject != subject
                    {
                        continue;
                    }
                    let candidate_terms = question_terms(
                        &card.topics,
                        &reinforce_core::content::search_text_for_question_card(&card),
                    );
                    let overlap = source_terms
                        .iter()
                        .filter(|term| candidate_terms.contains(*term))
                        .count();
                    if overlap == 0 {
                        continue;
                    }
                    let shared_topics: Vec<String> = card
                        .topics
                        .iter()
                        .filter(|topic| source_topics.iter().any(|existing| existing == *topic))
                        .cloned()
                        .collect();
                    let union = source_terms.len() + candidate_terms.len() - overlap;
                    let score = if union == 0 {
                        0.0
                    } else {
                        overlap as f64 / union as f64
                            + 0.25 * shared_topics.len() as f64
                            + if source_subject.as_deref() == Some(card.subject.as_str()) {
                                0.1
                            } else {
                                0.0
                            }
                    };
                    if score <= 0.0 {
                        continue;
                    }
                    let mut summary = question_summary(&card);
                    if let Value::Object(map) = &mut summary {
                        map.insert("shared_topics".to_owned(), json!(shared_topics));
                        map.insert("score".to_owned(), json!(score));
                        map.insert(
                            "stem_preview".to_owned(),
                            json!(
                                reinforce_core::content::search_text_for_blocks(&card.stem_blocks)
                                    .chars()
                                    .take(160)
                                    .collect::<String>()
                            ),
                        );
                    }
                    scored.push((score, summary));
                }
                scored.sort_by(|left, right| {
                    right
                        .0
                        .partial_cmp(&left.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| {
                            left.1["id"]
                                .as_str()
                                .unwrap_or_default()
                                .cmp(right.1["id"].as_str().unwrap_or_default())
                        })
                });
                Ok(scored
                    .into_iter()
                    .take(limit)
                    .map(|(_, summary)| summary)
                    .collect::<Vec<_>>())
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "questions": hits }))
    }

    #[tool(description = "List notes with optional subject and status filters.")]
    pub async fn note_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<NoteListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let status = params
            .status
            .as_deref()
            .map(CardStatus::from_str)
            .transpose()
            .map_err(|error| ErrorData::invalid_params(format!("invalid status: {error}"), None))?;
        let subject = option_subject(params.subject);
        let limit = limit_or(params.limit, 50, 200);
        let policy = auth.policy;
        let notes = self
            .state
            .with_db(move |database| {
                let all = reinforce_core::catalog_store::list_notes(
                    database.connection(),
                    subject.as_deref(),
                    status,
                    limit.saturating_mul(4),
                )?;
                let mut visible = Vec::new();
                for note in all {
                    if policy.can_read_card_status(&note.subject, note.status) {
                        visible.push(note);
                        if visible.len() >= limit {
                            break;
                        }
                    }
                }
                Ok(visible)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "notes": notes }))
    }

    #[tool(
        description = "Fetch a complete note by UUIDv7 along with the knowledge cards referenced in its outline."
    )]
    pub async fn note_get(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<NoteGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<NoteId>(&params.id, "id")?;
        let policy = auth.policy;
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let note = content_store::get_note(connection, &id)?
                    .ok_or_else(|| ApiError::not_found("note"))?;
                if !policy.can_read_card_status(&note.subject, note.status) {
                    return Err(ApiError::not_found("note"));
                }
                let card_ids = collect_outline_card_ids(&note.outline);
                let mut cards = Vec::with_capacity(card_ids.len());
                for card_id in card_ids {
                    if let Some(card) = content_store::get_knowledge_card(connection, &card_id)?
                        && policy.can_read_card_status(&card.subject, card.status)
                    {
                        cards.push(card);
                    }
                }
                Ok(json!({ "note": note, "cards": cards }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(description = "List exam sets with question counts and optional subject filter.")]
    pub async fn exam_set_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ExamSetListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let subject = option_subject(params.subject);
        let limit = limit_or(params.limit, 50, 200);
        let policy = auth.policy;
        let exam_sets = self
            .state
            .with_db(move |database| {
                let summaries = reinforce_core::catalog_store::list_exam_sets(
                    database.connection(),
                    subject.as_deref(),
                    limit.saturating_mul(4),
                )?;
                Ok(summaries
                    .into_iter()
                    .filter(|summary| policy.can_read_subject(&summary.exam_set.subject))
                    .take(limit)
                    .map(|summary| {
                        json!({
                            "exam_set": summary.exam_set,
                            "question_count": summary.question_count,
                            "published_question_count": summary.published_question_count,
                        })
                    })
                    .collect::<Vec<_>>())
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "exam_sets": exam_sets }))
    }

    #[tool(
        description = "Fetch one exam set with counted questions and a visibility-filtered question summary list."
    )]
    pub async fn exam_set_get(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ExamSetGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<reinforce_core::ExamSetId>(&params.id, "id")?;
        let limit = limit_or(params.question_limit, 200, 500);
        let policy = auth.policy;
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let set = content_store::get_exam_set(connection, &id)?
                    .ok_or_else(|| ApiError::not_found("exam_set"))?;
                if !policy.can_view_exam_set_with_db(connection, &set)? {
                    return Err(ApiError::not_found("exam_set"));
                }
                let cards = reinforce_core::catalog_store::list_question_cards(
                    connection,
                    &set.id,
                    None,
                    limit.saturating_mul(2),
                )?;
                let mut questions = Vec::new();
                let mut published = 0_usize;
                for card in cards {
                    if !policy.can_read_card_status(&card.subject, card.status) {
                        continue;
                    }
                    if card.status == CardStatus::Published {
                        published += 1;
                    }
                    questions.push(question_summary(&card));
                    if questions.len() >= limit {
                        break;
                    }
                }
                let groups = reinforce_core::catalog_store::list_question_groups(
                    connection, &set.id, limit,
                )?;
                Ok(json!({
                    "exam_set": set,
                    "question_count": questions.len(),
                    "published_question_count": published,
                    "questions": questions,
                    "question_groups": groups
                        .into_iter()
                        .map(|group| json!({"id": group.id, "title": group.title}))
                        .collect::<Vec<_>>(),
                }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(
        description = "Fetch one question group with its shared stem and visibility-filtered member questions."
    )]
    pub async fn question_group_get(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<QuestionGroupGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<reinforce_core::QuestionGroupId>(&params.id, "id")?;
        let limit = limit_or(params.question_limit, 200, 500);
        let policy = auth.policy;
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let group = content_store::get_question_group(connection, &id)?
                    .ok_or_else(|| ApiError::not_found("question_group"))?;
                if !policy.can_view_question_group_with_db(connection, &id)? {
                    return Err(ApiError::not_found("question_group"));
                }
                let mut statement = connection.prepare(
                    "SELECT id FROM question_cards WHERE question_group_id = ?1
                     ORDER BY question_no IS NULL, question_no, id",
                )?;
                let ids = statement
                    .query_map(rusqlite::params![group.id], |row| {
                        row.get::<_, QuestionCardId>(0)
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let mut questions = Vec::new();
                for id in ids {
                    let Some(card) = content_store::get_question_card(connection, &id)? else {
                        continue;
                    };
                    if !policy.can_read_card_status(&card.subject, card.status) {
                        continue;
                    }
                    questions.push(question_summary(&card));
                    if questions.len() >= limit {
                        break;
                    }
                }
                Ok(json!({ "question_group": group, "questions": questions }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(description = "List all nested subject groups and their assigned subjects.")]
    pub async fn subject_group_list(
        &self,
        extensions: Extensions,
        Parameters(_params): Parameters<SubjectGroupListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let policy = auth.policy;
        let groups = self
            .state
            .with_db(move |database| {
                let all = reinforce_core::subject_groups_store::list_subject_groups(
                    database.connection(),
                )?;
                if policy.has_unrestricted_subject_read() {
                    return Ok(all);
                }
                let filtered = all
                    .iter()
                    .filter(|group| policy.can_view_subject_group(group, &all))
                    .cloned()
                    .map(|mut group| {
                        group
                            .subjects
                            .retain(|subject| policy.can_read_subject(subject));
                        group
                    })
                    .collect();
                Ok(filtered)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "groups": groups }))
    }

    #[tool(description = "Traverse typed semantic edges from a card, question or question option.")]
    pub async fn card_get_graph(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<GraphParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let depth = params.depth.unwrap_or(1).min(16);
        let endpoint = match params.kind.as_str() {
            "card" => EdgeEndpoint::Card {
                id: parse_id::<KnowledgeCardId>(&params.id, "id")?,
            },
            "question" => EdgeEndpoint::Question {
                id: parse_id::<QuestionCardId>(&params.id, "id")?,
            },
            "option" => EdgeEndpoint::Option {
                id: parse_id::<QuestionCardId>(&params.id, "id")?,
                key: params
                    .key
                    .ok_or_else(|| ErrorData::invalid_params("key is required for option", None))?,
            },
            other => {
                return Err(ErrorData::invalid_params(
                    format!("unknown endpoint kind {other}"),
                    None,
                ));
            }
        };
        let policy = auth.policy;
        let nodes = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                if !endpoint_is_visible(connection, &endpoint, &policy)? {
                    return Err(ApiError::not_found("content"));
                }
                let visible = |candidate: &EdgeEndpoint| {
                    endpoint_is_visible(connection, candidate, &policy).unwrap_or(false)
                };
                Ok(reinforce_core::db::search::graph_neighbors_filtered(
                    connection, &endpoint, depth, visible,
                )?)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "nodes": nodes }))
    }

    #[tool(description = "Build a study weakness report for the token holder's own account.")]
    pub async fn study_weakness_report(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<WeaknessParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let policy = auth.policy;
        if !policy.can_use_study() {
            return Err(mcp_error(ApiError::forbidden(
                "agent token lacks study permission",
            )));
        }
        let target_user = match params.user_id {
            Some(value) => UserId::from_str(&value).map_err(|error| {
                ErrorData::invalid_params(format!("invalid user_id: {error}"), None)
            })?,
            None => policy.user_id.clone(),
        };
        if target_user != policy.user_id
            && !(policy.is_owner_account() && policy.has_unrestricted_subject_read())
        {
            return Err(mcp_error(ApiError::forbidden(
                "cannot inspect another user's study weakness report",
            )));
        }
        let limit = limit_or(params.limit, 50, 500);
        let report = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                if policy.has_unrestricted_subject_read() {
                    return Ok(build_report(connection, &target_user, limit)?);
                }
                let mut report = build_report(connection, &target_user, 10_000)?;
                report.knowledge_cards.retain(|entry| {
                    content_store::get_knowledge_card(connection, &entry.card_id)
                        .ok()
                        .flatten()
                        .is_some_and(|card| policy.can_read_card_status(&card.subject, card.status))
                });
                report.knowledge_cards.truncate(limit);

                report.questions.retain_mut(|entry| {
                    let visible = content_store::get_question_card(connection, &entry.question_id)
                        .ok()
                        .flatten()
                        .is_some_and(|card| {
                            policy.can_read_card_status(&card.subject, card.status)
                        });
                    if visible {
                        entry.linked_card_ids.retain(|card_id| {
                            content_store::get_knowledge_card(connection, card_id)
                                .ok()
                                .flatten()
                                .is_some_and(|card| {
                                    policy.can_read_card_status(&card.subject, card.status)
                                })
                        });
                    }
                    visible
                });
                report.questions.truncate(limit);

                report.confusable_pairs.retain(|pair| {
                    content_store::get_question_card(connection, &pair.question_id)
                        .ok()
                        .flatten()
                        .is_some_and(|card| policy.can_read_card_status(&card.subject, card.status))
                });
                report.confusable_pairs.truncate(limit);

                Ok(report)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "report": report }))
    }

    #[tool(
        description = "Read the token holder's own attempt history, newest first, filtered by readable subjects."
    )]
    pub async fn study_history(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<StudyHistoryParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let policy = auth.policy;
        if !policy.can_use_study() {
            return Err(mcp_error(ApiError::forbidden(
                "agent token lacks study permission",
            )));
        }
        let user_id = policy.user_id.clone();
        let subject = option_subject(params.subject);
        let card_id = params
            .card_id
            .as_deref()
            .map(|value| parse_id::<reinforce_core::CardId>(value, "card_id"))
            .transpose()?;
        let limit = limit_or(params.limit, 50, 200);
        let offset = offset_or(params.offset);
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let mut attempts = quiz_store::user_attempts(connection, &user_id)?;
                let mut entries = Vec::new();
                for attempt in attempts.drain(..) {
                    if let Some(card_id) = &card_id
                        && &attempt.card_id != card_id
                    {
                        continue;
                    }
                    // A study row only belongs to a card the caller may read.
                    // Both id types are UUIDv7, so resolve the question first and
                    // fall back to a knowledge card.
                    let mut visible_subject = None;
                    if let Ok(question_id) = attempt.card_id.as_str().parse::<QuestionCardId>()
                        && let Some(card) =
                            content_store::get_question_card(connection, &question_id)?
                    {
                        visible_subject = Some(card.subject);
                    }
                    if visible_subject.is_none()
                        && let Ok(knowledge_id) =
                            attempt.card_id.as_str().parse::<KnowledgeCardId>()
                        && let Some(card) =
                            content_store::get_knowledge_card(connection, &knowledge_id)?
                    {
                        visible_subject = Some(card.subject);
                    }
                    let Some(visible_subject) = visible_subject else {
                        continue;
                    };
                    if !policy.can_read_subject(&visible_subject) {
                        continue;
                    }
                    if let Some(subject) = &subject
                        && &visible_subject != subject
                    {
                        continue;
                    }
                    entries.push(json!({
                        "id": attempt.id,
                        "card_id": attempt.card_id,
                        "subject": visible_subject,
                        "direction": attempt.direction,
                        "session_mode": attempt.session_mode,
                        "is_correct": attempt.is_correct,
                        "duration_ms": attempt.duration_ms,
                        "confidence": attempt.confidence,
                        "error_tags": attempt.error_tags,
                        "created_at": attempt.created_at,
                    }));
                }
                entries.sort_by(|left, right| {
                    right["created_at"]
                        .as_str()
                        .unwrap_or_default()
                        .cmp(left["created_at"].as_str().unwrap_or_default())
                });
                let total = entries.len();
                let page: Vec<Value> = entries.into_iter().skip(offset).take(limit).collect();
                Ok(json!({
                    "attempts": page,
                    "returned": page.len(),
                    "offset": offset,
                    "total": total,
                }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(
        description = "List due questions for the token holder only, honouring both the subject scope and a new-question limit."
    )]
    pub async fn study_due_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<StudyDueParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let policy = auth.policy;
        if !policy.can_use_study() {
            return Err(mcp_error(ApiError::forbidden(
                "agent token lacks study permission",
            )));
        }
        let user_id = policy.user_id.clone();
        let subject = option_subject(params.subject);
        let new_limit = params.new_card_limit.unwrap_or(20).min(100);
        let limit = limit_or(params.limit, 50, 200);
        let now = Timestamp::now();
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let mut subjects = scoped_subjects(&policy);
                if let Some(subject) = subject {
                    match &mut subjects {
                        Some(list) => list.retain(|value| value == &subject),
                        None => subjects = Some(vec![subject]),
                    }
                }
                if subjects.as_ref().is_some_and(Vec::is_empty) {
                    return Ok(
                        json!({"questions": [], "returned": 0, "new_card_limit": new_limit}),
                    );
                }
                let due = quiz_store::due_questions_scoped(
                    connection,
                    &user_id,
                    now,
                    new_limit,
                    limit,
                    subjects.as_deref(),
                )?;
                let mut questions = Vec::new();
                for entry in due {
                    let Some(card) = content_store::get_question_card(connection, &entry.id)?
                    else {
                        continue;
                    };
                    if !policy.can_read_card_status(&card.subject, card.status) {
                        continue;
                    }
                    questions.push(json!({
                        "id": card.id,
                        "subject": card.subject,
                        "question_type": card.question_type,
                        "question_no": card.question_no,
                        "exam_set_id": card.exam_set_id,
                        "is_new": entry.is_new,
                    }));
                }
                Ok(json!({
                    "questions": questions,
                    "returned": questions.len(),
                    "new_card_limit": new_limit,
                }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(
        description = "List pending proposals the caller may see. Rejected proposals keep their review note."
    )]
    pub async fn proposal_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let status_text = params.status.unwrap_or_else(|| "pending".to_owned());
        let status = ProposalStatus::from_str(&status_text)
            .map_err(|error| ErrorData::invalid_params(format!("invalid status: {error}"), None))?;
        let limit = limit_or(params.limit, 50, 200);
        let policy = auth.policy;
        let proposals = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let all = content_store::list_proposals(connection, status)?;
                let mut visible = Vec::new();
                for proposal in all {
                    if policy.can_view_proposal_with_db(connection, &proposal)? {
                        visible.push(proposal);
                        if visible.len() >= limit {
                            break;
                        }
                    }
                }
                Ok(visible)
            })
            .await
            .map_err(mcp_error)?;
        success(json!({ "proposals": proposals }))
    }

    #[tool(description = "Read one proposal, its review note and its decoded batch operations.")]
    pub async fn proposal_get(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let policy = auth.policy;
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let proposal = content_store::get_proposal(connection, &id)?
                    .ok_or_else(|| ApiError::not_found("proposal"))?;
                if !policy.can_view_proposal_with_db(connection, &proposal)? {
                    return Err(ApiError::not_found("proposal"));
                }
                let operations = batch_from_proposal(&proposal)?.operations;
                Ok(json!({ "proposal": proposal, "operations": operations }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }

    #[tool(
        description = "Audit visible content for missing blobs, unparsed documents, unlinked images, missing answer provenance and cards with no source at all. Read-only; nothing is changed."
    )]
    pub async fn content_audit(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ContentAuditParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let subject = option_subject(params.subject);
        let limit = limit_or(params.limit, 100, 500);
        let blobs = self.state.blobs.clone();
        let policy = auth.policy;
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let mut issues: Vec<Value> = Vec::new();
                let mut truncated = false;
                let mut scanned_resources = 0_usize;
                let mut scanned_questions = 0_usize;

                let resource_ids =
                    crate::cli::ids::<ResourceId>(connection, "resources")?;
                for id in resource_ids {
                    let Some(resource) = content_store::get_resource(connection, &id)? else {
                        continue;
                    };
                    if !policy.can_preview_resource(connection, &resource.id)? {
                        continue;
                    }
                    scanned_resources += 1;
                    let path =
                        reinforce_core::proposal::media::blob_path(&blobs, resource.sha256.as_str());
                    if !path.is_file() {
                        issues.push(json!({
                            "kind": "missing_blob",
                            "entity": "resource",
                            "id": resource.id,
                            "title": resource.title,
                            "detail": format!("sha256 {} has no stored file", resource.sha256),
                        }));
                    }
                    if resource.kind == ResourceKind::Pdf
                        && resource.page_count.unwrap_or(0) <= 0
                    {
                        issues.push(json!({
                            "kind": "empty_parse",
                            "entity": "resource",
                            "id": resource.id,
                            "title": resource.title,
                            "detail": "pdf has no parsed page count",
                        }));
                    }
                    if resource.kind == ResourceKind::Image
                        && !content_store::resource_is_referenced(connection, &resource.id)?
                    {
                        issues.push(json!({
                            "kind": "unlinked_image",
                            "entity": "resource",
                            "id": resource.id,
                            "title": resource.title,
                            "detail": "no card, group, exam set or anchor references this image",
                        }));
                    }
                    if issues.len() >= limit {
                        truncated = true;
                        break;
                    }
                }

                if !truncated {
                    let question_ids =
                        crate::cli::ids::<QuestionCardId>(connection, "question_cards")?;
                    for id in question_ids {
                        let Some(card) = content_store::get_question_card(connection, &id)? else {
                            continue;
                        };
                        if let Some(subject) = &subject
                            && &card.subject != subject
                        {
                            continue;
                        }
                        if !policy.can_read_card_status(&card.subject, card.status) {
                            continue;
                        }
                        scanned_questions += 1;
                        let has_answer = card.answer.iter().any(|value| !value.trim().is_empty());
                        let has_basis = card
                            .answer_basis
                            .as_ref()
                            .is_some_and(|value| !value.trim().is_empty());
                        if has_answer
                            && !has_basis
                            && matches!(
                                card.answer_source_kind,
                                AnswerSourceKind::Inferred
                                    | AnswerSourceKind::OriginalAuthored
                                    | AnswerSourceKind::DuplicateQuestion
                            )
                        {
                            issues.push(json!({
                                "kind": "missing_provenance",
                                "entity": "question_card",
                                "id": card.id,
                                "subject": card.subject,
                                "detail": format!("{} answer has no answer_basis", card.answer_source_kind),
                            }));
                        }
                        let linked_cards: usize = card
                            .options
                            .iter()
                            .map(|option| option.linked_card_ids.len())
                            .sum();
                        if card.anchor_ids.is_empty()
                            && card.exam_set_id.is_none()
                            && linked_cards == 0
                        {
                            issues.push(json!({
                                "kind": "missing_source",
                                "entity": "question_card",
                                "id": card.id,
                                "subject": card.subject,
                                "detail": "no anchor, exam set or linked card connects this question to a source",
                            }));
                        }
                        if issues.len() >= limit {
                            truncated = true;
                            break;
                        }
                    }
                }

                let mut counts: std::collections::BTreeMap<&str, i64> =
                    std::collections::BTreeMap::new();
                for issue in &issues {
                    *counts
                        .entry(issue["kind"].as_str().unwrap_or("unknown"))
                        .or_insert(0) += 1;
                }
                Ok(json!({
                    "issues": issues,
                    "counts": counts,
                    "truncated": truncated,
                    "scanned": {"resources": scanned_resources, "questions": scanned_questions},
                }))
            })
            .await
            .map_err(mcp_error)?;
        success(result)
    }
}
