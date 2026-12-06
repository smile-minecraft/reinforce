use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hash::ContentHash;
use crate::primitives::{
    AnchorKind, AnswerSourceKind, CardStatus, DiagramSyntax, EdgeType, EndpointKind, ExportPolicy,
    GradingMode, KnowledgeCardId, ProposalKind, ProposalStatus, ProposalTargetKind,
    QuestionCardId, QuestionType, ResourceId, ResourceKind, Sensitivity, SourceKind, UserId,
    Verification, Visibility,
};
use crate::timestamp::Timestamp;
use crate::{AnchorId, CommentId, EdgeId, ExamSetId, NoteId, ProposalId, QuestionGroupId};

/// Serde default for `owner_user_id`: legacy proposal payloads predate
/// ownership, and the engine stamps the submitting account before any
/// row reaches the store (where the column is NOT NULL).
fn default_owner_user_id() -> UserId {
    UserId::nil()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    pub id: ResourceId,
    pub kind: ResourceKind,
    pub title: String,
    pub sha256: ContentHash,
    pub byte_size: i64,
    pub page_count: Option<i64>,
    #[serde(default)]
    pub width: Option<i64>,
    #[serde(default)]
    pub height: Option<i64>,
    pub license: Option<String>,
    pub attribution_url: Option<String>,
    pub attribution_notice: Option<String>,
    pub sensitivity: Sensitivity,
    pub export_policy: ExportPolicy,
    pub created_at: Timestamp,
    #[serde(default = "default_owner_user_id")]
    pub owner_user_id: UserId,
    #[serde(default)]
    pub visibility: Visibility,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSpan {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub id: AnchorId,
    pub resource_id: ResourceId,
    pub anchor_kind: AnchorKind,
    pub pdf_page: Option<i64>,
    pub printed_page: Option<i64>,
    pub legend_pdf_page: Option<i64>,
    pub rect: Option<NormalizedRect>,
    pub media_span: Option<MediaSpan>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcclusionMask {
    pub group_id: String,
    pub rect: NormalizedRect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramNodeBinding {
    pub node_id: String,
    pub card_id: KnowledgeCardId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub no: u32,
    pub x: f64,
    pub y: f64,
    pub label_x: f64,
    pub label_y: f64,
    pub term_primary: String,
    pub term_secondary: Option<String>,
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub linked_card_id: Option<KnowledgeCardId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Markdown {
        text: String,
    },
    Math {
        latex: String,
        display: bool,
    },
    Diagram {
        source: String,
        syntax: DiagramSyntax,
        svg_cache: Option<String>,
        node_bindings: Vec<DiagramNodeBinding>,
    },
    ImageOcclusion {
        resource_id: ResourceId,
        masks: Vec<OcclusionMask>,
    },
    Image {
        resource_id: ResourceId,
        #[serde(default)]
        alt: String,
        #[serde(default)]
        caption: Option<String>,
    },
    InteractivePins {
        resource_id: ResourceId,
        overlay_resource_id: Option<ResourceId>,
        pins: Vec<Pin>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeCard {
    pub id: KnowledgeCardId,
    pub subject: String,
    pub topics: Vec<String>,
    pub title: String,
    pub blocks: Vec<ContentBlock>,
    pub anchor_ids: Vec<AnchorId>,
    pub status: CardStatus,
    pub verification: Verification,
    pub unsure_count: u32,
    pub metadata: Value,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default = "default_owner_user_id")]
    pub owner_user_id: UserId,
    #[serde(default)]
    pub visibility: Visibility,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OutlineNode {
    Section {
        heading: String,
        intro_markdown: Option<String>,
        children: Vec<OutlineNode>,
    },
    CardRef {
        card_id: KnowledgeCardId,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: NoteId,
    pub subject: String,
    pub title: String,
    pub outline: Vec<OutlineNode>,
    pub view_settings: Value,
    pub status: CardStatus,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default = "default_owner_user_id")]
    pub owner_user_id: UserId,
    #[serde(default)]
    pub visibility: Visibility,
}

/// Collects every `KnowledgeCardId` referenced by an outline tree in pre-order.
pub fn collect_outline_card_ids(nodes: &[OutlineNode]) -> Vec<KnowledgeCardId> {
    let mut ids = Vec::new();
    for node in nodes {
        match node {
            OutlineNode::CardRef { card_id } => ids.push(card_id.clone()),
            OutlineNode::Section { children, .. } => {
                ids.extend(collect_outline_card_ids(children));
            }
        }
    }
    ids
}

impl Note {
    /// Returns every `KnowledgeCardId` referenced anywhere in this note's outline.
    pub fn outline_card_ids(&self) -> Vec<KnowledgeCardId> {
        collect_outline_card_ids(&self.outline)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExamSet {
    pub id: ExamSetId,
    pub subject: String,
    pub title: String,
    pub source_kind: SourceKind,
    pub exam_year: Option<i32>,
    pub source_resource_id: Option<ResourceId>,
    pub expected_questions: Option<u32>,
    pub metadata: Value,
    pub is_complete: bool,
    #[serde(default = "default_owner_user_id")]
    pub owner_user_id: UserId,
    #[serde(default)]
    pub visibility: Visibility,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionGroup {
    pub id: QuestionGroupId,
    pub exam_set_id: Option<ExamSetId>,
    pub title: Option<String>,
    pub shared_stem_blocks: Vec<ContentBlock>,
    #[serde(default = "default_owner_user_id")]
    pub owner_user_id: UserId,
    #[serde(default)]
    pub visibility: Visibility,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub key: String,
    pub content: String,
    pub explanation: Option<String>,
    pub linked_card_ids: Vec<KnowledgeCardId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionCard {
    pub id: QuestionCardId,
    pub exam_set_id: Option<ExamSetId>,
    pub question_group_id: Option<QuestionGroupId>,
    pub question_no: Option<u32>,
    pub subject: String,
    pub topics: Vec<String>,
    pub stem_blocks: Vec<ContentBlock>,
    pub explanation_blocks: Vec<ContentBlock>,
    pub anchor_ids: Vec<AnchorId>,
    pub question_type: QuestionType,
    pub grading_mode: GradingMode,
    pub options: Vec<QuestionOption>,
    pub answer: Vec<String>,
    pub accepted_answers: Vec<Vec<String>>,
    pub answer_source_kind: AnswerSourceKind,
    pub answer_basis: Option<String>,
    #[serde(default)]
    pub duplicate_question_id: Option<QuestionCardId>,
    pub status: CardStatus,
    pub verification: Verification,
    pub unsure_count: u32,
    pub metadata: Value,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default = "default_owner_user_id")]
    pub owner_user_id: UserId,
    #[serde(default)]
    pub visibility: Visibility,
}

/// Joins searchable values with single spaces so JSON punctuation is never indexed.
fn join_search_text(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Extracts readable content from typed blocks, never serde tags or field names.
pub fn search_text_for_blocks(blocks: &[ContentBlock]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Markdown { text } => parts.push(text),
            ContentBlock::Math { latex, .. } => parts.push(latex),
            ContentBlock::Diagram { source, .. } => parts.push(source),
            ContentBlock::ImageOcclusion { masks, .. } => {
                parts.extend(masks.iter().map(|mask| mask.group_id.as_str()));
            }
            ContentBlock::Image { alt, caption, .. } => {
                parts.push(alt);
                parts.extend(caption.as_deref());
            }
            ContentBlock::InteractivePins { pins, .. } => {
                for pin in pins {
                    parts.push(&pin.term_primary);
                    parts.extend(pin.term_secondary.as_deref());
                    parts.extend(pin.detail.as_deref());
                    parts.extend(pin.hint.as_deref());
                }
            }
        }
    }
    join_search_text(&parts)
}

pub fn search_text_for_knowledge_card(card: &KnowledgeCard) -> String {
    let block_text = search_text_for_blocks(&card.blocks);
    let mut parts: Vec<&str> = card.topics.iter().map(String::as_str).collect();
    parts.push(&block_text);
    join_search_text(&parts)
}

pub fn search_text_for_question_card(card: &QuestionCard) -> String {
    let stem_text = search_text_for_blocks(&card.stem_blocks);
    let explanation_text = search_text_for_blocks(&card.explanation_blocks);
    let mut parts: Vec<&str> = card.topics.iter().map(String::as_str).collect();
    parts.push(&stem_text);
    parts.push(&explanation_text);
    for option in &card.options {
        parts.push(&option.content);
        parts.extend(option.explanation.as_deref());
    }
    join_search_text(&parts)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalTarget {
    Resource(ResourceId),
    KnowledgeCard(KnowledgeCardId),
    Note(NoteId),
    ExamSet(ExamSetId),
    QuestionGroup(QuestionGroupId),
    QuestionCard(QuestionCardId),
    Edge(EdgeId),
}

impl ProposalTarget {
    pub fn kind(&self) -> ProposalTargetKind {
        match self {
            Self::Resource(_) => ProposalTargetKind::Resource,
            Self::KnowledgeCard(_) => ProposalTargetKind::KnowledgeCard,
            Self::Note(_) => ProposalTargetKind::Note,
            Self::ExamSet(_) => ProposalTargetKind::ExamSet,
            Self::QuestionGroup(_) => ProposalTargetKind::QuestionGroup,
            Self::QuestionCard(_) => ProposalTargetKind::QuestionCard,
            Self::Edge(_) => ProposalTargetKind::Edge,
        }
    }

    pub fn id(&self) -> String {
        match self {
            Self::Resource(id) => id.as_str(),
            Self::KnowledgeCard(id) => id.as_str(),
            Self::Note(id) => id.as_str(),
            Self::ExamSet(id) => id.as_str(),
            Self::QuestionGroup(id) => id.as_str(),
            Self::QuestionCard(id) => id.as_str(),
            Self::Edge(id) => id.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: ProposalId,
    pub target: ProposalTarget,
    pub payload: Value,
    pub submitted_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_by_user_id: Option<crate::primitives::UserId>,
    #[serde(default)]
    pub submitted_by_token_id: Option<String>,
    pub status: ProposalStatus,
    #[serde(default)]
    pub kind: ProposalKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_payload: Option<Value>,
    pub review_note: Option<String>,
    #[serde(default)]
    pub reviewed_by_user_id: Option<crate::primitives::UserId>,
    #[serde(default)]
    pub reviewed_by_token_id: Option<String>,
    #[serde(default)]
    pub reviewed_by_name: Option<String>,
    #[serde(default)]
    pub reviewed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub sync_cursor: i64,
}

/// W3C TextQuoteSelector anchor for a block- or text-anchored comment.
/// A whole-document comment carries no anchor (`None` on the comment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextQuoteSelector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_index_hint: Option<i64>,
    pub exact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
}

/// One sidebar comment (or a reply when `parent_id` is set) anchored to a
/// content entity. `entity_kind` uses the [`ProposalTargetKind`] wire names
/// (for example `"knowledge_card"`); comments attach to public content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: CommentId,
    pub entity_kind: String,
    pub entity_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<CommentId>,
    pub author_user_id: UserId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_token_id: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<TextQuoteSelector>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by_user_id: Option<UserId>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<Timestamp>,
}

impl Comment {
    pub fn is_resolved(&self) -> bool {
        self.resolved_at.is_some()
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }

    pub fn is_reply(&self) -> bool {
        self.parent_id.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EdgeEndpoint {
    Card { id: KnowledgeCardId },
    Question { id: QuestionCardId },
    Option { id: QuestionCardId, key: String },
}

impl EdgeEndpoint {
    pub fn kind(&self) -> EndpointKind {
        match self {
            Self::Card { .. } => EndpointKind::Card,
            Self::Question { .. } => EndpointKind::Question,
            Self::Option { .. } => EndpointKind::Option,
        }
    }

    pub fn id(&self) -> String {
        match self {
            Self::Card { id } => id.as_str(),
            Self::Question { id } | Self::Option { id, .. } => id.as_str(),
        }
    }

    pub fn option_key(&self) -> Option<&str> {
        match self {
            Self::Option { key, .. } => Some(key),
            _ => None,
        }
    }

    pub fn key(&self) -> String {
        match self.option_key() {
            Some(key) => format!("{}:{}:{}", self.kind(), self.id(), key),
            None => format!("{}:{}", self.kind(), self.id()),
        }
    }

    pub fn from_db_parts(
        kind: EndpointKind,
        id: &str,
        option_key: Option<&str>,
    ) -> crate::Result<Self> {
        match (kind, option_key) {
            (EndpointKind::Card, None) => Ok(Self::Card { id: id.parse()? }),
            (EndpointKind::Question, None) => Ok(Self::Question { id: id.parse()? }),
            (EndpointKind::Option, Some(key)) => Ok(Self::Option {
                id: id.parse()?,
                key: key.to_owned(),
            }),
            (kind, option) => Err(crate::primitives::Error::InvalidValue(
                "edge endpoint",
                format!("{kind} with option key {option:?}"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub id: EdgeId,
    pub edge_type: EdgeType,
    pub from: EdgeEndpoint,
    pub to: EdgeEndpoint,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub endpoint: EdgeEndpoint,
    pub depth: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::DiagramSyntax;

    #[test]
    fn block_search_text_excludes_json_keys_and_type_names() {
        let blocks = vec![
            ContentBlock::Markdown {
                text: "粒線體運輸 mechanism".to_owned(),
            },
            ContentBlock::Math {
                latex: "\\alpha + \\beta".to_owned(),
                display: false,
            },
            ContentBlock::Diagram {
                source: "A --> B".to_owned(),
                syntax: DiagramSyntax::Mermaid,
                svg_cache: None,
                node_bindings: Vec::new(),
            },
            ContentBlock::ImageOcclusion {
                resource_id: ResourceId::generate(),
                masks: vec![OcclusionMask {
                    group_id: "外膜".to_owned(),
                    rect: NormalizedRect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.1,
                        h: 0.1,
                    },
                }],
            },
            ContentBlock::Image {
                resource_id: ResourceId::generate(),
                alt: "橫斷面示意圖".to_owned(),
                caption: Some("圖 1：細胞結構".to_owned()),
            },
            ContentBlock::InteractivePins {
                resource_id: ResourceId::generate(),
                overlay_resource_id: None,
                pins: vec![Pin {
                    no: 1,
                    x: 0.2,
                    y: 0.3,
                    label_x: 0.4,
                    label_y: 0.5,
                    term_primary: "鈉幫浦".to_owned(),
                    term_secondary: Some("Na/K ATPase".to_owned()),
                    detail: Some("消耗 ATP".to_owned()),
                    hint: Some("位於膜上".to_owned()),
                    linked_card_id: None,
                }],
            },
        ];

        let text = search_text_for_blocks(&blocks);
        for needle in [
            "粒線體運輸",
            "\\alpha",
            "A --> B",
            "外膜",
            "橫斷面示意圖",
            "圖 1：細胞結構",
            "鈉幫浦",
            "Na/K ATPase",
            "消耗 ATP",
            "位於膜上",
        ] {
            assert!(text.contains(needle), "missing {needle} in {text}");
        }
        for absent in [
            "markdown",
            "math",
            "diagram",
            "image_occlusion",
            "image",
            "interactive_pins",
            "resource_id",
            "svg_cache",
            "caption",
            "type",
        ] {
            assert!(
                !text.contains(absent),
                "unexpected JSON token {absent} in {text}"
            );
        }
    }

    #[test]
    fn image_block_defaults_alt_and_caption() {
        let id = ResourceId::generate();
        let json = format!(r#"{{"type":"image","resource_id":"{}"}}"#, id.as_str());
        let block: ContentBlock = serde_json::from_str(&json).expect("image block");
        assert_eq!(
            block,
            ContentBlock::Image {
                resource_id: id.clone(),
                alt: String::new(),
                caption: None,
            }
        );

        let encoded = serde_json::to_value(&block).expect("encoded image block");
        assert_eq!(encoded["type"], "image");
        assert_eq!(encoded["resource_id"], id.as_str());
        assert_eq!(encoded["alt"], "");
        assert!(encoded["caption"].is_null());
    }
}
