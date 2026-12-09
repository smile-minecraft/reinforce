// Domain & API types mirroring crates/reinforce-core and crates/reinforce-server.

export type ResourceKind = 'pdf' | 'image' | 'audio' | 'video' | 'transcript' | 'web'
export type Sensitivity = 'normal' | 'restricted'
export type ExportPolicy = 'allow' | 'redact' | 'owner_only'
export type AnchorKind = 'pdf_page' | 'rect' | 'media_span'
export type CardStatus = 'draft' | 'staging' | 'published' | 'archived'
export type Verification = 'unchecked' | 'verified'
export type DiagramSyntax = 'mermaid' | 'tikz' | 'svg'
export type SourceKind = 'past_exam' | 'question_bank' | 'original' | 'custom'
export type QuestionType =
  | 'single_choice'
  | 'multiple_choice'
  | 'short_answer'
  | 'vocab'
  | 'image_qa'
  | 'image_occlusion'
  | 'pin_identify'
  | 'pin_locate'
export type GradingMode = 'exact' | 'any_accepted' | 'voided'
export type AnswerSourceKind =
  | 'official'
  | 'peer_note'
  | 'duplicate_question'
  | 'inferred'
  | 'original_authored'
  | 'unanswered'
export type EdgeType = 'tests' | 'confusable_with' | 'prerequisite' | 'variant_of'
export type AttemptDirection = 'default' | 'forward' | 'reverse'
export type SessionMode =
  | 'daily_due'
  | 'full_exam'
  | 'topic_drill'
  | 'practical_exam'
  | 'weakness_drill'
export type Confidence = 'certain' | 'split' | 'guessed'
export type SchedulingState = 'new' | 'learning' | 'review' | 'relearning'
export type AuthMode = 'single' | 'invite'
/**
 * Site-wide capabilities reported by GET /api/auth/session.
 * Mirrors `capability_name` in crates/reinforce-server/src/auth.rs
 * (the Capability enum in crates/reinforce-core/src/db/access.rs).
 * The server is the authority; the UI never derives caps from a role.
 */
export type CapabilityId =
  | 'read_public'
  | 'read_own'
  | 'write_own'
  | 'publish'
  | 'withdraw'
  | 'edit_public_own'
  | 'edit_public_any'
  | 'review'
  | 'verify'
  | 'comment'
  | 'resolve_comment_any'
  | 'delete_public'
  | 'revert_revision'
  | 'admin'
  | 'upload'
  | 'study'

export type UserRole = 'user' | 'contributor' | 'admin'
/** Roles assignable through an invite or the account list. */
export type AssignableRole = UserRole
export type ScopeKind = 'subject_group' | 'subject'

export interface ScopeGrantCompat {
  id: string
  user_id: string
  scope_kind: 'subject_group' | 'subject'
  scope_id: string
  role: UserRole
  granted_by?: string | null
  created_at: string
}

export interface ScopeGrantSpecCompat {
  scope_kind: 'subject_group' | 'subject'
  scope_id: string
  role: UserRole
}

export interface ScopeGrant {
  id: string
  user_id: string
  scope_kind: ScopeKind
  scope_id: string
  role: AssignableRole
  granted_by?: string | null
  created_at: string
}

/** Wire shape of InviteGrantSpec; subject-group templates use scope_kind. */
export interface ScopeGrantSpec {
  scope_kind: ScopeKind
  scope_id: string
  role: AssignableRole
}

export interface InviteSummary {
  id: string
  role: AssignableRole
  token_hint: string
  note: string | null
  created_by: string
  created_at: string
  expires_at: string
}

export interface UserAccount {
  user_id: string
  username: string
  display_name: string
  role: UserRole
  /** ISO timestamp of the latest login, when the server reports it. */
  last_login_at?: string | null
  disabled_at: string | null
  created_at: string
  /** Compatibility field; the server no longer sends subject grants. */
  grants?: ScopeGrant[]
}

export interface InviteList {
  invites: InviteSummary[]
}

export interface SetupRequest {
  setup_token: string
  username: string
  display_name?: string
  password: string
}

export interface SetupStatus {
  needs_setup: boolean
  authenticated_as_admin: boolean
}

export interface PasswordResetLink {
  reset_url: string
  token: string
  expires_at: string
}

export interface RedeemResetRequest {
  token: string
  new_password: string
}

export interface RedeemResetResponse {
  ok: boolean
}

export interface UserList {
  users: UserAccount[]
}

/** Plaintext is returned only once when the invite is created. */
export interface CreatedInvite {
  id: string
  code: string
  role: AssignableRole
  token_hint: string
  note: string | null
  expires_at: string
}

export interface CreateInviteRequest {
  expires_in_secs?: number
  role?: AssignableRole
  note?: string
}

export interface UpdateUserRequest {
  role?: UserRole
  disabled?: boolean
}

export interface ChangePasswordRequest {
  current_password: string
  new_password: string
}

export interface RevokedResponse {
  ok: boolean
  revoked: boolean
}

export interface NormalizedRect {
  x: number
  y: number
  w: number
  h: number
}

export interface NormalizedPoint {
  x: number
  y: number
}

export interface MediaSpan {
  start_ms: number
  end_ms: number
}

export interface Resource extends ContentAccess {
  id: string
  kind: ResourceKind
  title: string
  sha256: string
  byte_size: number
  page_count: number | null
  width?: number | null
  height?: number | null
  license: string | null
  attribution_url: string | null
  attribution_notice: string | null
  sensitivity: Sensitivity
  export_policy: ExportPolicy
  created_at: string
}

/** A one-time URL minted by `POST /api/resources/upload-tickets`. */
export interface UploadTicket {
  ticket: string
  upload_url: string
  method: 'PUT'
  kind: ResourceKind
  mime: string
  max_bytes: number
  expires_at: string
}

export interface UploadTicketRequest {
  title: string
  kind: ResourceKind
  mime: string
  max_bytes?: number
  expires_in_secs?: number
  page_count?: number
  width?: number
  height?: number
  license?: string
  attribution_url?: string
  attribution_notice?: string
  sensitivity?: Sensitivity
  export_policy?: ExportPolicy
}

export interface Anchor {
  id: string
  resource_id: string
  anchor_kind: AnchorKind
  pdf_page: number | null
  printed_page: number | null
  legend_pdf_page: number | null
  rect: NormalizedRect | null
  media_span: MediaSpan | null
}

export interface OcclusionMask {
  group_id: string
  rect: NormalizedRect
}

export interface DiagramNodeBinding {
  node_id: string
  card_id: string
}

export interface Pin {
  no: number
  x: number
  y: number
  label_x: number
  label_y: number
  term_primary: string
  term_secondary: string | null
  detail: string | null
  hint: string | null
  linked_card_id: string | null
}

// Discriminated union for the 5 first-class content blocks.
export type ContentBlock =
  | {
      type: 'markdown'
      text: string
    }
  | {
      type: 'math'
      latex: string
      display: boolean
    }
  | {
      type: 'diagram'
      source: string
      syntax: DiagramSyntax
      svg_cache: string | null
      node_bindings: DiagramNodeBinding[]
    }
  | {
      type: 'image_occlusion'
      resource_id: string
      masks: OcclusionMask[]
    }
  | {
      type: 'image'
      resource_id: string
      alt?: string
      caption?: string | null
    }
  | {
      type: 'interactive_pins'
      resource_id: string
      overlay_resource_id: string | null
      pins: Pin[]
    }


// Permissions v2: every content record carries who owns it, whether it is
// public, and what the current account may do with it. The interface reads
// `can` only; it never derives permissions from a role string.
export type Visibility = 'private' | 'public'

export interface ContentOwner {
  id: string
  display_name: string
}

export interface ContentCan {
  edit: boolean
  delete: boolean
  publish: boolean
  comment: boolean
  review: boolean
  /** Restoring an earlier version of this record. Admins only. */
  restore?: boolean
}

export interface ContentAccess {
  visibility?: Visibility
  owner?: ContentOwner
  can?: ContentCan
}

export interface KnowledgeCard extends ContentAccess {
  id: string
  subject: string
  topics: string[]
  title: string
  blocks: ContentBlock[]
  anchor_ids: string[]
  status: CardStatus
  verification: Verification
  unsure_count: number
  metadata: Record<string, unknown>
  created_at: string
  updated_at: string
}

export type OutlineNode =
  | {
      type: 'section'
      heading: string
      intro_markdown: string | null
      children: OutlineNode[]
    }
  | {
      type: 'card_ref'
      card_id: string
    }

export interface CanvasNodeLayout {
  card_id: string
  x: number
  y: number
  w: number
  h: number
}

export interface CanvasViewport {
  x: number
  y: number
  zoom: number
}

export interface CanvasViewSettings {
  version: 1
  nodes: CanvasNodeLayout[]
  viewport: CanvasViewport
}

export interface NoteViewSettings extends Record<string, unknown> {
  canvas?: CanvasViewSettings
}

export interface UpdateNoteViewSettingsRequest {
  canvas: CanvasViewSettings
}

export interface Note extends ContentAccess {
  id: string
  subject: string
  title: string
  outline: OutlineNode[]
  view_settings: NoteViewSettings
  status: CardStatus
  created_at: string
  updated_at: string
}

export interface ExamSet extends ContentAccess {
  id: string
  subject: string
  title: string
  source_kind: SourceKind
  exam_year: number | null
  source_resource_id: string | null
  expected_questions: number | null
  metadata: Record<string, unknown>
  is_complete: boolean
}

export interface QuestionOption {
  key: string
  content: string
  explanation?: string | null
  linked_card_ids: string[]
}

export interface QuestionCard extends ContentAccess {
  id: string
  exam_set_id: string | null
  question_group_id: string | null
  question_no: number | null
  subject: string
  topics: string[]
  stem_blocks: ContentBlock[]
  explanation_blocks?: ContentBlock[]
  anchor_ids: string[]
  question_type: QuestionType
  grading_mode: GradingMode
  options: QuestionOption[]
  answer?: string[]
  accepted_answers?: string[][]
  /** Pins a running pin question asks about; sent while the answer is hidden. */
  pin_targets?: number[]
  answer_source_kind: AnswerSourceKind
  answer_basis?: string | null
  duplicate_question_id?: string | null
  status: CardStatus
  verification: Verification
  unsure_count: number
  metadata: Record<string, unknown>
  created_at: string
  updated_at: string
}

export type EdgeEndpoint =
  | { kind: 'card'; id: string }
  | { kind: 'question'; id: string }
  | { kind: 'option'; id: string; key: string }

export interface GraphNode {
  endpoint: EdgeEndpoint
  depth: number
}

export type SearchResult =
  | { kind: 'knowledge_card'; id: string; title: string }
  | { kind: 'question_card'; id: string; title: ContentBlock[] }
  | { kind: 'note'; id: string; title: string }

export interface PinClick {
  no: number
  point: NormalizedPoint
}

// Discriminated union matching crates/reinforce-core/src/quiz/grade.rs
export type AnswerSubmission =
  | { kind: 'keys'; values: string[] }
  | { kind: 'text'; value: string }
  | { kind: 'pin_clicks'; clicks: PinClick[] }
  | { kind: 'timed_out' }

export interface QuizAnswer {
  submission: AnswerSubmission
  confidence: Confidence
  error_tags?: string[]
  index?: number
}

export interface SubjectGroup {
  id: string
  parent_id: string | null
  name: string
  sort_order: number
  subjects: string[]
  created_at: string
  updated_at: string
}

export interface CreateSubjectGroupRequest {
  parent_id?: string | null
  name: string
  subjects?: string[]
  sort_order?: number
}

export interface UpdateSubjectGroupRequest {
  parent_id?: string | null
  name?: string
  subjects?: string[]
  sort_order?: number
}

export interface CardQuestionsResponse {
  question_ids: string[]
  count: number
}

export interface ExamSetMeta {
  id: string
  title: string
  exam_year: number | null
  subject: string
}

export interface GradingOutcome {
  is_correct: boolean
  scoreable: boolean
  voided: boolean
  affects_scheduling: boolean
  note: string
}

export interface AnswerRecord {
  index: number
  question_id: string
  submission: AnswerSubmission
  confidence: Confidence
  duration_ms: number
  created_at: string
  timed_out: boolean
}

export interface GradedAnswer {
  record: AnswerRecord
  outcome: GradingOutcome
}

export interface Score {
  correct: number
  scoreable: number
  voided: number
  ratio: number
}

// Wire representation from serde's externally-tagged Rust enum SessionState
export type RawSessionState =
  | 'NotStarted'
  | 'Submitted'
  | { InProgress: { index: number } }
  | { Paused: { index: number } }
  | { Expired: { index: number } }
  | SessionState

// Normalized discriminated union used across the frontend
export type SessionState =
  | { status: 'not_started' }
  | { status: 'in_progress'; index: number }
  | { status: 'paused'; index: number }
  | { status: 'expired'; index: number }
  | { status: 'submitted' }

export function parseSessionState(raw: RawSessionState): SessionState {
  if (raw === 'NotStarted') return { status: 'not_started' }
  if (raw === 'Submitted') return { status: 'submitted' }
  if (typeof raw === 'object' && raw !== null) {
    if ('status' in raw) return raw
    if ('InProgress' in raw) return { status: 'in_progress', index: raw.InProgress.index }
    if ('Paused' in raw) return { status: 'paused', index: raw.Paused.index }
    if ('Expired' in raw) return { status: 'expired', index: raw.Expired.index }
  }
  return { status: 'not_started' }
}

// Wire representation from serde's externally-tagged Rust enum TickOutcome
export type RawTickOutcome =
  | 'None'
  | {
      QuestionTimedOut: { index: number; graded: GradedAnswer }
      revealed_question?: QuestionCard | null
    }
  | { SessionExpired: { index: number } }
  | TickOutcome

export type TickOutcome =
  | { type: 'none' }
  | {
      type: 'question_timed_out'
      index: number
      graded: GradedAnswer
      revealed_question?: QuestionCard | null
    }
  | { type: 'session_expired'; index: number }

export function parseTickOutcome(raw: RawTickOutcome): TickOutcome {
  if (raw === 'None') return { type: 'none' }
  if (typeof raw === 'object' && raw !== null) {
    if ('type' in raw) return raw as TickOutcome
    if ('QuestionTimedOut' in raw) {
      return {
        type: 'question_timed_out',
        index: raw.QuestionTimedOut.index,
        graded: raw.QuestionTimedOut.graded,
        revealed_question: raw.revealed_question ?? null,
      }
    }
    if ('SessionExpired' in raw) {
      return { type: 'session_expired', index: raw.SessionExpired.index }
    }
  }
  return { type: 'none' }
}

export interface SessionOptions {
  question_limit?: number
  new_card_limit?: number
  total_time_secs?: number
  seconds_per_question?: number
  affects_scheduling?: boolean
  pin_radius?: number
}

export interface CreateSessionRequest {
  mode: SessionMode
  exam_set_id?: string
  subject_group_id?: string
  subject?: string
  knowledge_card_ids?: string[]
  question_ids?: string[]
  options?: SessionOptions
}

export interface CreateSessionResponse {
  session_id: string
  state: SessionState
  question_count: number
}

export interface SessionSnapshot {
  session_id: string
  mode: SessionMode
  state: SessionState
  question: QuestionCard | null
  question_count: number
  questions?: QuestionCard[]
  question_groups?: Record<string, QuestionGroup>
  exam_sets?: Record<string, ExamSetMeta>
  answers?: AnswerRecord[]
  graded?: GradedAnswer[]
}

export interface SelectSessionQuestionResponse {
  state: SessionState
  question: QuestionCard | null
}

export interface SubmitAnswerResponse {
  state: SessionState
  index?: number
  grading: GradingOutcome | null
  revealed_question?: QuestionCard | null
}

export interface FinishSessionResponse {
  attempts_written: number
  score: Score
  graded?: GradedAnswer[]
  revealed_questions?: QuestionCard[]
}

export interface ScoreResponse {
  score: Score
  graded_count: number
}

export interface AttemptLog {
  id: string
  user_id: string
  card_id: string
  direction: AttemptDirection
  session_mode: SessionMode
  submitted_payload: Record<string, unknown>
  is_correct: boolean
  duration_ms: number
  confidence: Confidence
  error_tags: string[]
  created_at: string
  sync_cursor: number
  affects_scheduling: boolean
}

export interface CardScheduling {
  user_id: string
  card_id: string
  direction: AttemptDirection
  stability: number
  difficulty: number
  reps: number
  lapses: number
  state: SchedulingState
  last_review_at: string | null
  due_at: string | null
  desired_retention: number
  updated_at: string
}

export interface KnowledgeWeakness {
  card_id: string
  attempts: number
  error_rate: number
  hesitant_rate: number
  average_duration_ms: number
  score: number
}

export interface QuestionWeakness {
  question_id: string
  attempts: number
  error_rate: number
  hesitant_rate: number
  average_duration_ms: number
  score: number
  linked_card_ids: string[]
}

export interface ConfusablePair {
  question_id: string
  wrong_option: string
  correct_option: string
  count: number
}

export interface WeaknessReport {
  knowledge_cards: KnowledgeWeakness[]
  questions: QuestionWeakness[]
  confusable_pairs: ConfusablePair[]
}

export interface ApiMeta {
  version: string
  auth_mode: AuthMode
  /** Admin-configured site name; null means the product default applies. */
  site_name: string | null
}

export interface AuthStatus {
  auth_mode: AuthMode
  needs_owner_setup: boolean
  authenticated: boolean
  role: UserRole | null
}

export interface AuthSession {
  user_id: string
  role: UserRole
  /** Shown beside owned content; older servers omit it. */
  display_name?: string
  /** Capabilities granted by the server for this session (GET /api/auth/session). */
  caps: CapabilityId[]
  can_manage_tokens?: boolean
  can_review?: boolean
  can_submit_proposals?: boolean
}

// Proposals & Triage
export type ProposalStatus = 'pending' | 'approved' | 'rejected' | 'withdrawn'

/** A publish request waits for review; a direct write is only a revision record. */
export type ProposalKind = 'publish_request' | 'direct'

/** Who sent a request: the account, and whether one of its agent tokens did it. */
export interface ProposalSubmitter {
  id: string
  display_name: string
  via_token: boolean
}

export type OperationKind =
  | 'resource'
  | 'anchor'
  | 'knowledge_card'
  | 'note'
  | 'exam_set'
  | 'question_group'
  | 'question_card'
  | 'edge'

export type ProposalTarget =
  | { resource: string }
  | { knowledge_card: string }
  | { note: string }
  | { exam_set: string }
  | { question_group: string }
  | { question_card: string }
  | { edge: string }

export function parseProposalTarget(target: ProposalTarget): {
  kind: Exclude<OperationKind, 'anchor'>
  id: string
} {
  if ('resource' in target) return { kind: 'resource', id: target.resource }
  if ('knowledge_card' in target) return { kind: 'knowledge_card', id: target.knowledge_card }
  if ('note' in target) return { kind: 'note', id: target.note }
  if ('exam_set' in target) return { kind: 'exam_set', id: target.exam_set }
  if ('question_group' in target) return { kind: 'question_group', id: target.question_group }
  if ('question_card' in target) return { kind: 'question_card', id: target.question_card }
  return { kind: 'edge', id: target.edge }
}

export interface QuestionGroup extends ContentAccess {
  id: string
  exam_set_id: string | null
  title: string | null
  shared_stem_blocks: ContentBlock[]
}

export interface Edge {
  id: string
  edge_type: EdgeType
  from: EdgeEndpoint
  to: EdgeEndpoint
  created_at?: string
}

// Discriminated union by `op` matching StoredOperation in crates/reinforce-core/src/proposal/batch.rs
export type BatchOperation =
  | { op: 'resource'; temp_ref?: string | null; id?: string; data: Resource }
  | { op: 'anchor'; temp_ref?: string | null; id?: string; data: Anchor }
  | { op: 'knowledge_card'; temp_ref?: string | null; id?: string; data: KnowledgeCard }
  | { op: 'note'; temp_ref?: string | null; id?: string; data: Note }
  | { op: 'exam_set'; temp_ref?: string | null; id?: string; data: ExamSet }
  | { op: 'question_group'; temp_ref?: string | null; id?: string; data: QuestionGroup }
  | { op: 'question_card'; temp_ref?: string | null; id?: string; data: QuestionCard }
  | { op: 'edge'; temp_ref?: string | null; id?: string; data: Edge }

export interface BatchPayload {
  format?: string
  actor?: unknown
  operations: BatchOperation[]
}

export interface Proposal {
  id: string
  target: ProposalTarget
  payload: BatchPayload
  /** Older servers send a bare actor string such as `agent:ingestor`. */
  submitted_by: ProposalSubmitter | string
  kind?: ProposalKind
  /**
   * The targets as they were before this request, for a request that changes
   * content that already exists. `null` or missing means everything is new.
   */
  base_payload?: BatchPayload | null
  /** The owner changed the private original after sending; it cannot be approved. */
  outdated?: boolean
  status: ProposalStatus
  review_note: string | null
  reviewed_by_name?: string | null
  reviewed_at?: string | null
  created_at: string
  updated_at: string
  sync_cursor: number
}

export interface ApproveProposalRequest {
  /** The request's `updated_at` as the reviewer saw it; a newer one answers 409. */
  expected_updated_at: string
  verify: boolean
}

export interface ListProposalsQuery {
  status?: ProposalStatus
  /** `true` lists the caller's own requests; `false` is the review queue. */
  mine?: boolean
}

export type ReviseEntityKind =
  | 'knowledge_card'
  | 'question_card'
  | 'note'
  | 'exam_set'
  | 'question_group'

export type ReviseableEntity =
  | KnowledgeCard
  | QuestionCard
  | Note
  | ExamSet
  | QuestionGroup

export interface ReviseEntityRequest {
  expected_updated_at?: string | null
  data: Record<string, unknown>
  publish_now?: boolean
}

export interface ReviseEntityResponse {
  proposal: Proposal
  published: boolean
  applied: number
  entity: ReviseableEntity
}

export type ValidationRule =
  | 'answer_provenance'
  | 'original_anti_fabrication'
  | 'type_grading_consistency'
  | 'count_conservation'
  | 'referential_integrity'
  | 'verification_lock'
  | 'temp_ref'
  | 'operation_shape'

export interface ValidationErrorItem {
  op_index: number | null
  temp_ref: string | null
  field_path: string
  rule: ValidationRule | string
  message: string
}

export interface ValidationReport {
  errors: ValidationErrorItem[]
}

export interface PinAdjustment {
  no?: number
  index?: number
  x: number
  y: number
  label_x: number
  label_y: number
}

export interface PinAdjustTarget {
  operation_index: number
  field: 'blocks' | 'stem_blocks' | 'explanation_blocks' | 'shared_stem_blocks'
  block_index: number
}

export interface AdjustPinsRequest {
  resource_id?: string
  target?: PinAdjustTarget
  pins: PinAdjustment[]
}

export interface AdjustPinsResponse {
  id: string
  adjusted: number
}

export interface UpdateOperationRequest {
  data: BatchOperation['data']
}

// Export Center
export type ExportFormat = 'pdf' | 'markdown'
export type ExportPreset = 'standard' | 'goodnotes' | 'worksheet'

export type ExportScope =
  | { kind: 'note'; note_id: string }
  | { kind: 'subject'; subject: string }
  | { kind: 'weakness'; threshold: number }

export interface ExportRequest {
  format: ExportFormat
  preset?: ExportPreset
  scope: ExportScope
  web_base_url?: string
}

export interface ExportResult {
  blob: Blob
  filename: string
  contentType: string
}

// Device sync (crates/reinforce-server/src/routes/sync.rs)
export interface UserCardMeta {
  user_id: string
  card_id: string
  starred: boolean
  personal_tags: string[]
  personal_note: string | null
  updated_at: string
}

export interface SyncPushAttemptsRequest {
  attempts: AttemptLog[]
}

export interface SyncPushAttemptsResult {
  accepted: number
  duplicates: number
  cursor: number
}

export interface SyncPullAttemptsResult {
  attempts: AttemptLog[]
  next_cursor: number
  has_more: boolean
}

export interface SyncPushUserCardMetaRequest {
  user_card_meta: UserCardMeta[]
}

export interface SyncPushUserCardMetaResult {
  applied: number
  kept: number
}
export interface SyncPullUserCardMetaResult {
  user_card_meta: UserCardMeta[]
}

export interface SyncContentAsset {
  resource_id: string
  sha256: string
  byte_size: number
}

export interface SyncContentSnapshot {
  unchanged: false
  snapshot_sha256: string
  bundle_jsonl: string
  assets: SyncContentAsset[]
}

export interface SyncContentUnchanged {
  unchanged: true
  snapshot_sha256: string
}

export type SyncContentResponse = SyncContentSnapshot | SyncContentUnchanged

// MCP agent tokens (invite mode, owner only)
/** Agent permissions; mirrors `AgentPermission` in crates/reinforce-core/src/db/auth.rs. */
export type AgentPermission =
  | 'read'
  | 'write'
  | 'upload'
  | 'publish'
  | 'comment'
  | 'study'
  | 'review'
  | 'admin'

export interface AgentTokenSummary {
  id: string
  user_id?: string
  name: string | null
  permissions: AgentPermission[]
  /** Capabilities this token effectively receives (owner caps intersected). */
  effective_caps?: CapabilityId[]
  /** Deprecated: subject limits are retired; the field is ignored. */
  subject_group_id?: string | null
  created_at: string
  last_used_at?: string | null
}

export interface CreateAgentTokenRequest {
  name?: string
  permissions?: AgentPermission[]
  subject_group_id?: string | null
}

export interface UpdateAgentTokenRequest {
  name?: string
  permissions?: AgentPermission[]
  /** `null` removes the subject limit; leaving it out keeps it. */
  subject_group_id?: string | null
}

export interface ServerSettings {
  review_required: boolean
  /** Admin-configured site name; null means the product default applies. */
  site_name: string | null
}

/** PUT /api/settings body; `site_name` is tri-state and may be omitted. */
export interface UpdateServerSettingsRequest {
  review_required?: boolean
  /** Omitted = unchanged; null/blank = clear to the default; string = set it. */
  site_name?: string | null
}

export interface AgentTokenList {
  tokens: AgentTokenSummary[]
}

/** Returned once on creation; `token` is the only time the plaintext is visible. */
export interface CreatedAgentToken extends AgentTokenSummary {
  token: string
}

export interface RevokeAgentTokenResponse {
  ok: boolean
  revoked: boolean
}

// MCP OAuth 2.1
export type OAuthDecision = 'approve' | 'deny'

export interface OAuthConsentClient {
  client_id: string
  name: string
  is_dynamic: boolean
  redirect_uri: string
  redirect_origin: string
}

export interface OAuthAuthorizeContext {
  client: OAuthConsentClient
  requested_scopes: string[]
  allowed_scopes: string[]
  default_scopes: string[]
  subject_groups: Array<{ id: string; name: string }>
  resource: string | null
  state: string | null
  code_challenge: string
}

export interface OAuthAuthorizationRequest {
  decision: OAuthDecision
  client_id: string
  redirect_uri: string
  state: string | null
  code_challenge: string
  code_challenge_method: 'S256'
  resource: string | null
  permissions: AgentPermission[]
  subject_group_id: string | null
}

export interface OAuthRedirectResponse {
  redirect_to: string
}

export interface OAuthMeta {
  mcp_url: string
  dcr_enabled: boolean
}

export interface OAuthGrant {
  id: string
  client_id: string
  client_name: string | null
  is_dynamic: boolean
  permissions: string[]
  subject_group_id: string | null
  created_at: string
  last_used_at: string | null
  revoked_at: string | null
}

export interface OAuthClient {
  client_id: string
  name: string
  redirect_uris: string[]
  is_dynamic: boolean
  is_confidential: boolean
  created_at: string
}

/** The secret is present only in the response that creates the client. */
export interface CreatedOAuthClient extends OAuthClient {
  client_secret?: string | null
}

export interface CreateOAuthClientRequest {
  name: string
  redirect_uris: string[]
  is_confidential: boolean
}

// Personal library (permissions v2)
// Block-anchored comments on public reading pages (permissions v2).
export type CommentTargetKind = 'note' | 'knowledge_card' | 'question_card' | 'question_group' | 'exam_set'

export interface TextQuoteSelector {
  exact: string
  prefix: string
  suffix: string
  /** Hint of the enclosing block, used to pick between repeated quotes. */
  block_hint?: string | null
}

export interface CommentAnchor extends TextQuoteSelector {
  /** Which block the quote was taken from, when the reader knows it. */
  block_ref?: string | null
}

export interface CommentThread {
  id: string
  target_kind: CommentTargetKind
  target_id: string
  anchor: CommentAnchor
  resolved: boolean
  resolved_by?: ContentOwner | null
  resolved_at?: string | null
  created_at: string
  updated_at: string
}

export interface CommentMessage {
  id: string
  thread_id: string
  body: string
  author: ContentOwner
  created_at: string
  updated_at: string
}

export interface CommentThreadView extends CommentThread {
  messages: CommentMessage[]
  /** True when the signed-in account wrote the thread's opening message. */
  mine: boolean
  /** Per-message ownership, for authors editing their own words. */
  messageMine: string[]
}

export interface CreateCommentRequest {
  anchor: CommentAnchor
  body: string
}

export interface CreateCommentReplyRequest {
  body: string
}

export interface UpdateCommentRequest {
  body: string
}

export interface SetCommentResolvedRequest {
  resolved: boolean
}

// Version history: every applied change of a record, newest first.
export type VersionSource = 'direct' | 'proposal' | 'restore'

export interface EntityVersion {
  version: number
  kind: ReviseEntityKind
  id: string
  /** The record as it was right after this change. */
  data: ReviseableEntity
  actor: ContentOwner
  /** True when the change arrived through an agent token. */
  via_token: boolean
  source: VersionSource
  /** For a restore, the version it was restored from. */
  restored_from?: number | null
  created_at: string
}

export interface RestoreVersionRequest {
  expected_updated_at?: string | null
}

export type LibraryEntityKind = ReviseEntityKind

export interface LibraryFolder {
  id: string
  parent_id: string | null
  name: string
  sort_order: number
  subjects: string[]
  created_at: string
  updated_at: string
}

export interface LibraryEntry {
  kind: LibraryEntityKind
  id: string
  title: string
  subject: string
  exam_set_id?: string | null
  visibility: Visibility
  owner: ContentOwner
  updated_at: string
}

export interface LibraryTree {
  folders: LibraryFolder[]
  entries: LibraryEntry[]
}

export interface LibraryTreeResponse {
  public: LibraryTree
  mine: LibraryTree
}

export interface CreateLibraryFolderRequest {
  name: string
  parent_id?: string | null
  subjects?: string[]
}

export interface UpdateLibraryFolderRequest {
  name?: string
  parent_id?: string | null
  subjects?: string[]
}

export interface CreateEntityRequest {
  kind: LibraryEntityKind
  data: Record<string, unknown>
}

export interface UpdateEntityRequest {
  expected_updated_at: string | null
  data: Record<string, unknown>
}
