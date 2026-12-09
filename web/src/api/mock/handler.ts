import { answerPinNos } from '../../study/pinLogic.ts'
import { applyPinAdjustments } from '../../triage/pinAdjust.ts'
import type {
  AdjustPinsRequest,
  AnswerRecord,
  BatchOperation,
  CreateEntityRequest,
  AgentTokenSummary,
  CreateAgentTokenRequest,
  CreateInviteRequest,
  CreateOAuthClientRequest,
  OAuthClient,
  OAuthGrant,
  CreateLibraryFolderRequest,
  CreateSessionRequest,
  CreateSubjectGroupRequest,
  ExamSet,
  ExamSetMeta,
  InviteSummary,
  KnowledgeCard,
  UserAccount,
  UpdateAgentTokenRequest,
  UpdateUserRequest,
  ExportRequest,
  GradedAnswer,
  GradingOutcome,
  Note,
  OutlineNode,
  Proposal,
  ProposalTarget,
  QuestionCard,
  QuestionGroup,
  QuizAnswer,
  ReviseEntityKind,
  ReviseEntityRequest,
  ReviseableEntity,
  Score,
  SessionMode,
  SessionState,
  SubjectGroup,
  ServerSettings,
  UpdateEntityRequest,
  UpdateLibraryFolderRequest,
  UpdateNoteViewSettingsRequest,
  UpdateOperationRequest,
  UpdateSubjectGroupRequest,
  UploadTicketRequest,
  UserRole,
  ValidationErrorItem,
} from '../types'
import type { SearchHit } from '../../workspace/searchTargets.ts'
import { isDescendantOrSelf, resolveGroupSubjects } from '../../workspace/workspaceLogic.ts'
import { normalizeSubjects } from '../../workspace/analyticsFilter.ts'
import {
  MOCK_ANCHORS,
  MOCK_EDGES,
  MOCK_EXAM_SETS,
  MOCK_GRAPH,
  MOCK_INVITES,
  MOCK_KNOWLEDGE_CARDS,
  MOCK_NOTES,
  MOCK_PROPOSALS,
  MOCK_QUESTION_GROUPS,
  MOCK_QUESTIONS,
  MOCK_RESOURCES,
  MOCK_SUBJECT_GROUPS,
  MOCK_USERS,
  filterMockWeakness,
  MOCK_WEAKNESS,
} from './data.ts'
import { mintMockUploadTicket, redeemMockUploadTicket } from './uploads.ts'
import {
  applyDirectWrite,
  buildLibraryTree,
  checkDirectWrite,
  currentMockAuthMode,
  currentMockPersona,
  decorate,
  isVisibleTo,
  type LibrarySource,
  type MockFolder,
  MOCK_PERSONAS,
  ownerOf,
} from './library.ts'
import { seedLibraryCards, seedLibraryFolders, seedLibraryNotes } from './librarySeed.ts'
import { loadMockState, saveMockState, type SavedMockState } from './persist.ts'
import {
  approveRequest,
  canReadRequest,
  listRequests,
  presentProposal,
  publishEntity,
  rejectRequest,
  type ReviewStores,
  submitterRecord,
  withdrawRequest,
} from './review.ts'
import { seedReviewCards, seedReviewNotes, seedReviewRequests } from './reviewSeed.ts'
import {
  appendMessage,
  canResolve,
  commentGate,
  createThread,
  emptyCommentStores,
  isCommentAuthor,
  presentThread,
  resolveThread,
  type CommentStores,
} from './comments.ts'
import {
  emptyVersionStores,
  findVersion,
  listVersions,
  recordVersion,
  restoreGate,
  type VersionStores,
} from './versions.ts'

const mockNotes: Note[] = [
  ...MOCK_NOTES.map((n) => structuredClone(n)),
  ...seedLibraryNotes(),
  ...seedReviewNotes(),
]
const mockKnowledgeCards: KnowledgeCard[] = [
  ...MOCK_KNOWLEDGE_CARDS.map((c) => structuredClone(c)),
  ...seedLibraryCards(),
  ...seedReviewCards(),
]
// Requests from before the contract name an agent only; they came from Blake's tokens.
const LEGACY_SUBMITTER = {
  id: MOCK_PERSONAS['user-b'].user_id,
  display_name: MOCK_PERSONAS['user-b'].display_name,
  via_token: true,
}
const mockProposals: Proposal[] = [
  ...MOCK_PROPOSALS.map((p) => {
    const copy = structuredClone(p)
    copy.kind = 'publish_request'
    copy.submitted_by = submitterRecord(copy, LEGACY_SUBMITTER)
    return copy
  }),
  ...seedReviewRequests({ cards: mockKnowledgeCards, notes: mockNotes }),
]
const mockQuestions: QuestionCard[] = MOCK_QUESTIONS.map((q) => structuredClone(q))
const mockQuestionStore = mockQuestions
const mockExamSets: ExamSet[] = MOCK_EXAM_SETS.map((e) => structuredClone(e))
const mockQuestionGroups: QuestionGroup[] = MOCK_QUESTION_GROUPS.map((g) => structuredClone(g))
const mockEntities: Record<ReviseEntityKind, ReviseableEntity[]> = {
  knowledge_card: mockKnowledgeCards,
  question_card: mockQuestions,
  note: mockNotes,
  exam_set: mockExamSets,
  question_group: mockQuestionGroups,
}
let mockSubjectGroups: SubjectGroup[] = MOCK_SUBJECT_GROUPS.map((g) => structuredClone(g))
let mockGroupCounter = 100
let mockLibraryFolders: MockFolder[] = seedLibraryFolders()
let mockLibraryCounter = 500

/** Records the signed-in mock account may read, with its `can` attached. */
function visibleList<T extends { visibility?: Note['visibility']; owner?: Note['owner'] }>(
  items: T[],
): T[] {
  const persona = currentMockPersona()
  return items.filter((item) => isVisibleTo(persona, item)).map((item) => decorate(persona, item))
}

function visibleOne<T extends { visibility?: Note['visibility']; owner?: Note['owner'] }>(
  item: T | undefined,
  label: string,
): { status: number; body: unknown } {
  const persona = currentMockPersona()
  if (!item || !isVisibleTo(persona, item)) {
    return { status: 404, body: { error: { code: 'not_found', message: `${label} not found` } } }
  }
  return { status: 200, body: decorate(persona, item) }
}

/**
 * The list endpoints answer one page. A request that names a limit stops there,
 * the way the server's own page does, so a mock subject with more questions
 * than a page holds behaves like the real one.
 */
function limitedPage<T>(items: T[], url: URL): T[] {
  const raw = url.searchParams.get('limit')
  if (raw === null) return items
  const limit = Number(raw)
  return Number.isFinite(limit) && limit > 0 ? items.slice(0, Math.floor(limit)) : items
}

function mockLibraryId(): string {
  mockLibraryCounter += 1
  return `01a21714-c98d-7000-a000-${String(mockLibraryCounter).padStart(12, '0')}`
}

function questionTitle(question: QuestionCard): string {
  const text = question.stem_blocks
    .map((block) => (block.type === 'markdown' ? block.text : ''))
    .join(' ')
    .replace(/[#*_`>[\]]/g, '')
    .trim()
  return text.length > 80 ? `${text.slice(0, 79)}…` : text
}

function librarySources(): LibrarySource[] {
  return [
    ...mockNotes.map((note) => ({ ...note, kind: 'note' as const })),
    ...mockKnowledgeCards.map((card) => ({ ...card, kind: 'knowledge_card' as const })),
    ...mockExamSets.map((exam) => ({ ...exam, kind: 'exam_set' as const })),
    ...mockQuestions.map((question) => ({
      kind: 'question_card' as const,
      id: question.id,
      title: questionTitle(question),
      subject: question.subject,
      exam_set_id: question.exam_set_id,
      visibility: question.visibility,
      owner: question.owner,
      updated_at: question.updated_at,
    })),
  ]
}
let mockProposalCounter = 200

function collectMockOutlineCardIds(nodes: OutlineNode[]): Set<string> {
  const ids = new Set<string>()
  for (const node of nodes) {
    if (node.type === 'card_ref') ids.add(node.card_id)
    else {
      for (const childId of collectMockOutlineCardIds(node.children)) ids.add(childId)
    }
  }
  return ids
}

function validateMockProposal(proposal: Proposal): ValidationErrorItem[] {
  const errors: ValidationErrorItem[] = []
  proposal.payload.operations.forEach((op, index) => {
    if (op.op === 'knowledge_card') {
      if (!op.data.title.trim()) {
        errors.push({
          op_index: index,
          temp_ref: op.temp_ref ?? null,
          field_path: 'title',
          rule: 'operation_shape',
          message: 'title cannot be empty',
        })
      }
    }
    if (op.op === 'question_card') {
      if (
        (op.data.answer_source_kind === 'inferred' ||
          op.data.answer_source_kind === 'original_authored') &&
        !(op.data.answer_basis ?? '').trim()
      ) {
        errors.push({
          op_index: index,
          temp_ref: op.temp_ref ?? null,
          field_path: 'answer_basis',
          rule: 'answer_provenance',
          message: 'answer_basis is required when answer_source_kind is inferred or original_authored',
        })
      }
      if (op.data.answer_source_kind === 'inferred' && op.data.anchor_ids.length === 0) {
        errors.push({
          op_index: index,
          temp_ref: op.temp_ref ?? null,
          field_path: 'anchor_ids',
          rule: 'answer_provenance',
          message: 'inferred answers require at least one source anchor',
        })
      }
    }
  })
  return errors
}

function buildMinimalPdf(title: string, subtitle: string): Blob {
  const safe = (s: string) => s.replace(/[^\x20-\x7e]/g, '?').replace(/[()\\]/g, '\\$&')
  const stream = `BT /F1 18 Tf 56 740 Td (${safe(title)}) Tj 0 -28 Td /F1 12 Tf (${safe(subtitle)}) Tj 0 -24 Td (Generated by Reinforce mock export preview.) Tj ET`
  const objects = [
    '1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj',
    '2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj',
    '3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj',
    `4 0 obj << /Length ${stream.length} >> stream\n${stream}\nendstream endobj`,
    '5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj',
  ]
  let pdf = '%PDF-1.4\n'
  const offsets: number[] = [0]
  for (const obj of objects) {
    offsets.push(pdf.length)
    pdf += `${obj}\n`
  }
  const xrefPos = pdf.length
  pdf += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`
  for (let i = 1; i < offsets.length; i += 1) {
    pdf += `${String(offsets[i]).padStart(10, '0')} 00000 n \n`
  }
  pdf += `trailer << /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefPos}\n%%EOF\n`
  return new Blob([pdf], { type: 'application/pdf' })
}

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff
  for (const byte of bytes) {
    crc ^= byte
    for (let j = 0; j < 8; j += 1) {
      crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1))
    }
  }
  return (crc ^ 0xffffffff) >>> 0
}

function buildMinimalZip(filename: string, content: string): Blob {
  const enc = new TextEncoder()
  const nameBytes = enc.encode(filename)
  const dataBytes = enc.encode(content)
  const crc = crc32(dataBytes)

  const localHeader = new ArrayBuffer(30 + nameBytes.length)
  const lv = new DataView(localHeader)
  lv.setUint32(0, 0x04034b50, true)
  lv.setUint16(4, 20, true)
  lv.setUint16(6, 0, true)
  lv.setUint16(8, 0, true)
  lv.setUint16(10, 0, true)
  lv.setUint16(12, 0, true)
  lv.setUint32(14, crc, true)
  lv.setUint32(18, dataBytes.length, true)
  lv.setUint32(22, dataBytes.length, true)
  lv.setUint16(26, nameBytes.length, true)
  lv.setUint16(28, 0, true)
  new Uint8Array(localHeader, 30).set(nameBytes)

  const cdOffset = localHeader.byteLength + dataBytes.length
  const cdHeader = new ArrayBuffer(46 + nameBytes.length)
  const cv = new DataView(cdHeader)
  cv.setUint32(0, 0x02014b50, true)
  cv.setUint16(4, 20, true)
  cv.setUint16(6, 20, true)
  cv.setUint16(8, 0, true)
  cv.setUint16(10, 0, true)
  cv.setUint16(12, 0, true)
  cv.setUint16(14, 0, true)
  cv.setUint32(16, crc, true)
  cv.setUint32(20, dataBytes.length, true)
  cv.setUint32(24, dataBytes.length, true)
  cv.setUint16(28, nameBytes.length, true)
  cv.setUint16(30, 0, true)
  cv.setUint16(32, 0, true)
  cv.setUint16(34, 0, true)
  cv.setUint16(36, 0, true)
  cv.setUint32(38, 0, true)
  cv.setUint32(42, 0, true)
  new Uint8Array(cdHeader, 46).set(nameBytes)

  const eocd = new ArrayBuffer(22)
  const ev = new DataView(eocd)
  ev.setUint32(0, 0x06054b50, true)
  ev.setUint16(4, 0, true)
  ev.setUint16(6, 0, true)
  ev.setUint16(8, 1, true)
  ev.setUint16(10, 1, true)
  ev.setUint32(12, cdHeader.byteLength, true)
  ev.setUint32(16, cdOffset, true)
  ev.setUint16(20, 0, true)

  return new Blob([localHeader, dataBytes, cdHeader, eocd], { type: 'application/zip' })
}

interface MockSession {
  id: string
  mode: SessionMode
  questions: QuestionCard[]
  state: SessionState
  deferGrading: boolean
  affectsScheduling: boolean
  pinRadius: number
  secondsPerQuestion: number | null
  totalTimeSecs: number | null
  questionStartedAt: number
  questionElapsedMs: number
  totalStartedAt: number
  totalElapsedMs: number
  answers: AnswerRecord[]
  graded: GradedAnswer[]
}

const sessions = new Map<string, MockSession>()
let sessionCounter = 1

function stripSecretFields(q: QuestionCard): QuestionCard {
  return {
    ...q,
    pin_targets: answerPinNos(q),
    answer: undefined,
    accepted_answers: undefined,
    answer_basis: undefined,
    explanation_blocks: undefined,
    options: q.options.map((o) => ({ ...o, explanation: undefined })),
  }
}

function normalizeTerm(v: string): string {
  return v.trim().replace(/\s+/g, ' ').toLowerCase()
}

function gradeQuestion(
  q: QuestionCard,
  answer: QuizAnswer,
  pinRadius: number,
  affectsScheduling: boolean,
): GradingOutcome {
  if (q.grading_mode === 'voided') {
    return {
      is_correct: true,
      scoreable: false,
      voided: true,
      affects_scheduling: false,
      note: 'voided question',
    }
  }
  const sub = answer.submission
  if (sub.kind === 'timed_out') {
    return {
      is_correct: false,
      scoreable: true,
      voided: false,
      affects_scheduling: affectsScheduling,
      note: 'timed out',
    }
  }
  if (q.question_type === 'pin_locate' && sub.kind === 'pin_clicks') {
    const pins = q.stem_blocks.flatMap((b) => (b.type === 'interactive_pins' ? b.pins : []))
    const expectedNos = (q.answer ?? []).map((n) => Number(n))
    const targets = expectedNos.length > 0 ? expectedNos : pins.map((p) => p.no)
    const aspect = 800 / 500
    const allHit = targets.every((no) => {
      const pin = pins.find((p) => p.no === no)
      const click = sub.clicks.find((c) => c.no === no)
      if (!pin || !click) return false
      const dx = (click.point.x - pin.x) * aspect
      const dy = click.point.y - pin.y
      return Math.hypot(dx, dy) <= pinRadius
    })
    return {
      is_correct: allHit,
      scoreable: true,
      voided: false,
      affects_scheduling: affectsScheduling,
      note: allHit ? 'all pins hit' : 'pin missed',
    }
  }
  if (q.question_type === 'pin_identify' && sub.kind === 'keys') {
    const pins = q.stem_blocks.flatMap((b) => (b.type === 'interactive_pins' ? b.pins : []))
    const targets = answerPinNos(q)
    const ok =
      sub.values.length === targets.length &&
      targets.every((no, index) => {
        const pin = pins.find((item) => item.no === no)
        return [pin?.term_primary, pin?.term_secondary].some(
          (term) => term && normalizeTerm(term) === normalizeTerm(sub.values[index]),
        )
      })
    return {
      is_correct: ok,
      scoreable: true,
      voided: false,
      affects_scheduling: affectsScheduling,
      note: ok ? 'all pin terms matched' : 'pin term mismatch',
    }
  }
  if (q.question_type === 'pin_identify' && sub.kind === 'text') {
    const pins = q.stem_blocks.flatMap((b) => (b.type === 'interactive_pins' ? b.pins : []))
    const norm = normalizeTerm(sub.value)
    const candidates = new Set<string>()
    for (const p of pins) {
      candidates.add(normalizeTerm(p.term_primary))
      if (p.term_secondary) candidates.add(normalizeTerm(p.term_secondary))
    }
    for (const grp of q.accepted_answers ?? []) {
      for (const item of grp) candidates.add(normalizeTerm(item))
    }
    const ok = candidates.has(norm)
    return {
      is_correct: ok,
      scoreable: true,
      voided: false,
      affects_scheduling: affectsScheduling,
      note: ok ? 'all pin terms matched' : 'pin term mismatch',
    }
  }
  if (sub.kind === 'text') {
    const norm = normalizeTerm(sub.value)
    const groups = [q.answer ?? [], ...(q.grading_mode === 'any_accepted' ? (q.accepted_answers ?? []) : [])]
    const ok = groups.some((g) => g.some((c) => normalizeTerm(c) === norm))
    return {
      is_correct: ok,
      scoreable: true,
      voided: false,
      affects_scheduling: affectsScheduling,
      note: ok ? 'text answer accepted' : 'text answer rejected',
    }
  }
  if (sub.kind === 'keys') {
    const canon = (arr: string[]) => [...arr].map((s) => s.trim()).filter(Boolean).sort().join('|')
    const submitted = canon(sub.values)
    const groups = [q.answer ?? [], ...(q.grading_mode === 'any_accepted' ? (q.accepted_answers ?? []) : [])]
    const ok = submitted.length > 0 && groups.some((g) => canon(g) === submitted)
    return {
      is_correct: ok,
      scoreable: true,
      voided: false,
      affects_scheduling: affectsScheduling,
      note: ok ? 'answer combination accepted' : 'answer combination rejected',
    }
  }
  return {
    is_correct: false,
    scoreable: true,
    voided: false,
    affects_scheduling: affectsScheduling,
    note: 'invalid submission',
  }
}

function computeScore(s: MockSession): Score {
  let correct = 0
  let scoreable = 0
  let voided = 0
  for (const g of s.graded) {
    if (g.outcome.voided) {
      voided += 1
      continue
    }
    if (g.outcome.scoreable) {
      scoreable += 1
      if (g.outcome.is_correct) correct += 1
    }
  }
  return {
    correct,
    scoreable,
    voided,
    ratio: scoreable === 0 ? 0 : correct / scoreable,
  }
}

function toWireState(state: SessionState): unknown {
  switch (state.status) {
    case 'not_started':
      return 'NotStarted'
    case 'submitted':
      return 'Submitted'
    case 'in_progress':
      return { InProgress: { index: state.index } }
    case 'paused':
      return { Paused: { index: state.index } }
    case 'expired':
      return { Expired: { index: state.index } }
  }
}

let mockSettings: ServerSettings = { review_required: true, site_name: null }
let mockInvites: InviteSummary[] = MOCK_INVITES.map((invite) => structuredClone(invite))
let mockUsers: UserAccount[] = MOCK_USERS.map((user) => structuredClone(user))
let mockAccessCounter = 100

// Agent tokens and OAuth records are kept in-process for the demo tab.
// The plaintext key only ever leaves the server at creation time, exactly
// like the real endpoints: listings carry the summary, never the secret.
// These stores are deliberately not persisted across reloads.
let mockAgentTokens: (AgentTokenSummary & { token: string })[] = [
  {
    id: 'mock-token-readonly',
    name: 'Claude · 閱讀',
    permissions: ['read'],
    created_at: '2026-01-05T09:00:00.000Z',
    last_used_at: '2026-01-06T09:00:00.000Z',
    token: 'mock-agent-token-readonly',
  },
]

// A couple of pre-connected apps so the merged "connected AI" list has
// something to show before the visitor creates a key of their own.
let mockOAuthGrants: OAuthGrant[] = [
  {
    id: 'mock-grant-chatgpt',
    client_id: 'mock-client-chatgpt',
    client_name: 'ChatGPT',
    is_dynamic: false,
    permissions: ['read', 'write', 'upload'],
    subject_group_id: null,
    created_at: '2026-01-04T09:00:00.000Z',
    last_used_at: '2026-01-07T09:00:00.000Z',
    revoked_at: null,
  },
  {
    id: 'mock-grant-cursor',
    client_id: 'mock-client-cursor',
    client_name: 'Cursor',
    is_dynamic: true,
    permissions: ['read'],
    subject_group_id: null,
    created_at: '2026-01-03T09:00:00.000Z',
    last_used_at: null,
    revoked_at: null,
  },
]

let mockOAuthClients: OAuthClient[] = [
  {
    client_id: 'mock-client-chatgpt',
    name: 'ChatGPT',
    redirect_uris: ['https://chatgpt.com/connector/oauth'],
    is_dynamic: false,
    is_confidential: true,
    created_at: '2026-01-02T09:00:00.000Z',
  },
]

function errorBody(code: string, message: string, status: number): { status: number; body: unknown } {
  return { status, body: { error: { code, message } } }
}

const REVISE_ENTITY_KINDS: ReviseEntityKind[] = [
  'knowledge_card',
  'question_card',
  'note',
  'exam_set',
  'question_group',
]

function isReviseEntityKind(value: string): value is ReviseEntityKind {
  return REVISE_ENTITY_KINDS.includes(value as ReviseEntityKind)
}

function mockRequestRole(init?: RequestInit): UserRole {
  const headers = new Headers(init?.headers)
  const role = headers.get('x-mock-role')
  return role && ['user', 'contributor', 'admin'].includes(role)
    ? (role as UserRole)
    : 'admin'
}

const MOCK_ROLES: UserRole[] = ['user', 'contributor', 'admin']

/**
 * `?mockRole=member` in the dev URL lets a reviewer inspect a permission state;
 * the choice sticks for the browser session so a reload keeps it.
 */
function mockRoleOverride(): UserRole | null {
  if (typeof window === 'undefined') return null
  const requested = new URLSearchParams(window.location.search).get('mockRole')
  if (requested) {
    if (!MOCK_ROLES.includes(requested as UserRole)) return null
    window.sessionStorage.setItem('reinforce:mock-role', requested)
    return requested as UserRole
  }
  const stored = window.sessionStorage.getItem('reinforce:mock-role')
  return stored && MOCK_ROLES.includes(stored as UserRole) ? (stored as UserRole) : null
}

function canSubmitRevision(role: UserRole): boolean {
  return role === 'admin' || role === 'contributor'
}

function canPublishRevision(role: UserRole): boolean {
  return role === 'admin'
}

function findMockEntity(kind: ReviseEntityKind, id: string): ReviseableEntity | undefined {
  return mockEntities[kind].find((entity) => entity.id === id)
}

const mockCommentStores: CommentStores = emptyCommentStores()
const mockVersionStores: VersionStores = emptyVersionStores()

/** Every applied write leaves one entry in the record's version trail. */
function noteAppliedWrite(
  kind: ReviseEntityKind,
  entity: ReviseableEntity,
  source: 'direct' | 'proposal' | 'restore',
  restoredFrom: number | null = null,
): void {
  recordVersion(mockVersionStores, currentMockPersona(), kind, entity, source, new Date().toISOString(), restoredFrom)
}

function ensureSeedVersions(): void {
  for (const kind of REVISE_ENTITY_KINDS) {
    for (const entity of mockEntities[kind]) {
      const has = mockVersionStores.versions.some((entry) => entry.kind === kind && entry.id === entity.id)
      if (!has) {
        const created = (entity as { created_at?: string }).created_at ?? '2026-01-01T00:00:00.000Z'
        const actor = entity.owner ?? { id: MOCK_PERSONAS['user-b'].user_id, display_name: MOCK_PERSONAS['user-b'].display_name }
        mockVersionStores.versions.push({
          version: 1,
          kind,
          id: entity.id,
          data: structuredClone(entity),
          actor: { ...actor },
          via_token: false,
          source: 'direct',
          restored_from: null,
          created_at: created,
        })
      }
    }
  }
}
ensureSeedVersions()

function storeMockEntity(kind: ReviseEntityKind, entity: ReviseableEntity): void {
  touchedEntities.add(`${kind}:${entity.id}`)
  const entities = mockEntities[kind]
  const index = entities.findIndex((item) => item.id === entity.id)
  if (index >= 0) entities[index] = entity
  else entities.push(entity)
}

function applyRevisionData(
  existing: ReviseableEntity,
  data: Record<string, unknown>,
  role: UserRole,
): ReviseableEntity {
  const base = existing as unknown as Record<string, unknown>
  const merged: Record<string, unknown> = { ...base, ...data, id: base.id }
  for (const key of ['created_at', 'anchor_ids', 'verification', 'unsure_count']) {
    if (key in base) merged[key] = structuredClone(base[key])
    else delete merged[key]
  }
  if (role !== 'admin' && 'verification' in merged) merged.verification = 'unchecked'
  return merged as unknown as ReviseableEntity
}

function hasUpdatedAt(kind: ReviseEntityKind): boolean {
  return kind === 'knowledge_card' || kind === 'question_card' || kind === 'note'
}

function expectedUpdatedAtError(
  kind: ReviseEntityKind,
  expected: string | null | undefined,
): { status: number; body: unknown } | null {
  if (hasUpdatedAt(kind)) {
    return typeof expected === 'string'
      ? null
      : errorBody('invalid_request', 'expected_updated_at is required for this entity kind', 400)
  }
  return expected === undefined || expected === null
    ? null
    : errorBody('invalid_request', 'expected_updated_at is not supported for this entity kind', 400)
}

function validateRevisedEntity(
  kind: ReviseEntityKind,
  entity: ReviseableEntity,
): ValidationErrorItem[] {
  const errors: ValidationErrorItem[] = []
  const data = entity as unknown as Record<string, unknown>
  const title = typeof data.title === 'string' ? data.title.trim() : ''

  if (
    ['knowledge_card', 'note', 'exam_set'].includes(kind) &&
    typeof data.title === 'string' &&
    !title
  ) {
    errors.push({
      op_index: null,
      temp_ref: null,
      field_path: 'title',
      rule: 'operation_shape',
      message: 'title cannot be empty',
    })
  }

  if (kind === 'question_card') {
    const provenance = data.answer_source_kind
    if (
      (provenance === 'inferred' || provenance === 'original_authored') &&
      !(typeof data.answer_basis === 'string' && data.answer_basis.trim())
    ) {
      errors.push({
        op_index: null,
        temp_ref: null,
        field_path: 'answer_basis',
        rule: 'answer_provenance',
        message: 'answer_basis is required when answer_source_kind is inferred or original_authored',
      })
    }
    if (provenance === 'inferred' && Array.isArray(data.anchor_ids) && data.anchor_ids.length === 0) {
      errors.push({
        op_index: null,
        temp_ref: null,
        field_path: 'anchor_ids',
        rule: 'answer_provenance',
        message: 'inferred answers require at least one source anchor',
      })
    }
  }

  return errors
}

function createReviseProposal(
  kind: ReviseEntityKind,
  entity: ReviseableEntity,
  published: boolean,
  now: string,
  previous: ReviseableEntity | null = null,
): Proposal {
  const proposal: Proposal = {
    id: `01a21714-d200-7000-8000-${String(++mockProposalCounter).padStart(12, '0')}`,
    target: { [kind]: entity.id } as unknown as ProposalTarget,
    payload: {
      format: 'reinforce_batch_v1',
      actor: published ? 'mock-reviewer' : 'mock-user',
      operations: [
        { op: kind, id: entity.id, data: structuredClone(entity) } as unknown as BatchOperation,
      ],
    },
    kind: published ? 'direct' : 'publish_request',
    base_payload: previous
      ? {
          format: 'reinforce_batch_v1',
          operations: [
            { op: kind, id: entity.id, data: structuredClone(previous) } as unknown as BatchOperation,
          ],
        }
      : null,
    submitted_by: {
      id: currentMockPersona().user_id,
      display_name: currentMockPersona().display_name,
      via_token: false,
    },
    status: published ? 'approved' : 'pending',
    review_note: null,
    reviewed_by_name: published ? 'mock-reviewer' : null,
    reviewed_at: published ? now : null,
    created_at: now,
    updated_at: now,
    sync_cursor: 300 + mockProposalCounter,
  }
  mockProposals.push(proposal)
  return proposal
}

function handleMockReviseEntity(
  kind: ReviseEntityKind,
  id: string,
  init?: RequestInit,
): { status: number; body: unknown } {
  const body = JSON.parse(String(init?.body ?? '{}')) as ReviseEntityRequest
  const expected = body.expected_updated_at
  const expectedError = expectedUpdatedAtError(kind, expected)
  if (expectedError) return expectedError

  const data = body.data
  if (!data || typeof data !== 'object' || Array.isArray(data)) {
    return {
      status: 422,
      body: {
        error: {
          code: 'validation_failed',
          message: 'revised entity failed validation',
          details: {
            errors: [
              {
                op_index: null,
                temp_ref: null,
                field_path: 'data',
                rule: 'operation_shape',
                message: 'data must be an object',
              },
            ],
          },
        },
      },
    }
  }

  const existing = findMockEntity(kind, id)
  if (!existing) return errorBody('not_found', `${kind} not found`, 404)

  const base = existing as unknown as Record<string, unknown>
  const role = mockRequestRole(init)
  const publish = body.publish_now === true
  if (publish && !canPublishRevision(role)) {
    return errorBody('forbidden', 'review permission is required to publish a revision', 403)
  }
  if (!publish && !canSubmitRevision(role)) {
    return errorBody('forbidden', 'contributor permission is required to submit a revision', 403)
  }

  if (hasUpdatedAt(kind) && expected !== base.updated_at) {
    return {
      status: 409,
      body: {
        error: {
          code: 'conflict',
          message: 'expected_updated_at does not match entity',
          details: { current_updated_at: base.updated_at },
        },
      },
    }
  }

  const next = applyRevisionData(existing, data, role)
  const errors = validateRevisedEntity(kind, next)
  if (errors.length > 0) {
    return {
      status: 422,
      body: {
        error: {
          code: 'validation_failed',
          message: 'revised entity failed validation',
          details: { errors },
        },
      },
    }
  }

  const applied = publish ? 1 : 0
  const now = new Date().toISOString()
  if ('updated_at' in base) (next as unknown as Record<string, unknown>).updated_at = now
  if (publish) {
    storeMockEntity(kind, next)
    noteAppliedWrite(kind, next, 'proposal')
  }
  const proposal = createReviseProposal(kind, next, publish, now, existing)

  return {
    status: 200,
    body: {
      proposal: structuredClone(proposal),
      published: publish,
      applied,
      entity: structuredClone(next),
    },
  }
}

function stringField(data: Record<string, unknown>, key: string): string {
  const value = data[key]
  return typeof value === 'string' ? value.trim() : ''
}

function creationError(field: string, message: string): { status: number; body: unknown } {
  return {
    status: 422,
    body: {
      error: {
        code: 'validation_failed',
        message: 'new record failed validation',
        details: {
          errors: [
            { op_index: null, temp_ref: null, field_path: field, rule: 'operation_shape', message },
          ],
        },
      },
    },
  }
}

/** `POST /entities`: new content is always private and owned by the caller. */
function handleMockCreateEntity(init?: RequestInit): { status: number; body: unknown } {
  const persona = currentMockPersona()
  const body = JSON.parse(String(init?.body ?? '{}')) as CreateEntityRequest
  if (!isReviseEntityKind(body.kind)) return errorBody('invalid_request', 'unknown entity kind', 400)
  const data = body.data && typeof body.data === 'object' ? body.data : {}
  const subject = stringField(data, 'subject')
  if (!subject && body.kind !== 'question_group') return creationError('subject', 'subject is required')
  const now = new Date().toISOString()
  const access = { visibility: 'private' as const, owner: ownerOf(persona) }
  const id = mockLibraryId()

  switch (body.kind) {
    case 'note': {
      const title = stringField(data, 'title')
      if (!title) return creationError('title', 'title is required')
      const note: Note = {
        id,
        subject,
        title,
        outline: Array.isArray(data.outline) ? (structuredClone(data.outline) as OutlineNode[]) : [],
        view_settings: {},
        status: 'draft',
        created_at: now,
        updated_at: now,
        ...access,
      }
      mockNotes.push(note)
      touchedEntities.add(`note:${note.id}`)
      return { status: 200, body: decorate(persona, note) }
    }
    case 'knowledge_card': {
      const title = stringField(data, 'title')
      if (!title) return creationError('title', 'title is required')
      const card: KnowledgeCard = {
        id,
        subject,
        topics: Array.isArray(data.topics) ? (data.topics as string[]) : [],
        title,
        blocks: Array.isArray(data.blocks) ? (structuredClone(data.blocks) as KnowledgeCard['blocks']) : [],
        anchor_ids: [],
        status: 'draft',
        verification: 'unchecked',
        unsure_count: 0,
        metadata: {},
        created_at: now,
        updated_at: now,
        ...access,
      }
      mockKnowledgeCards.push(card)
      touchedEntities.add(`knowledge_card:${card.id}`)
      return { status: 200, body: decorate(persona, card) }
    }
    case 'exam_set': {
      const title = stringField(data, 'title')
      if (!title) return creationError('title', 'title is required')
      const exam: ExamSet = {
        id,
        subject,
        title,
        source_kind: 'custom',
        exam_year: null,
        source_resource_id: null,
        expected_questions: null,
        metadata: {},
        is_complete: false,
        ...access,
      }
      mockExamSets.push(exam)
      touchedEntities.add(`exam_set:${exam.id}`)
      return { status: 200, body: decorate(persona, exam) }
    }
    case 'question_card': {
      const stem = Array.isArray(data.stem_blocks) ? (data.stem_blocks as QuestionCard['stem_blocks']) : []
      if (stem.length === 0) return creationError('stem_blocks', 'the question needs a stem')
      const options = Array.isArray(data.options) ? (data.options as QuestionCard['options']) : []
      const answer = Array.isArray(data.answer) ? (data.answer as string[]) : []
      if (options.length < 2) return creationError('options', 'add at least two options')
      if (answer.length !== 1 || !options.some((o) => o.key === answer[0])) {
        return creationError('answer', 'pick exactly one correct option')
      }
      const examSetId = stringField(data, 'exam_set_id') || null
      if (examSetId) {
        const exam = mockExamSets.find((e) => e.id === examSetId)
        if (!exam || !isVisibleTo(persona, exam) || exam.visibility !== 'private') {
          return creationError('exam_set_id', 'exam set not found')
        }
      }
      const siblings = examSetId ? mockQuestions.filter((q) => q.exam_set_id === examSetId) : []
      const question: QuestionCard = {
        id,
        exam_set_id: examSetId,
        question_group_id: null,
        question_no: examSetId ? siblings.length + 1 : null,
        subject,
        topics: [],
        stem_blocks: structuredClone(stem),
        explanation_blocks: Array.isArray(data.explanation_blocks)
          ? (structuredClone(data.explanation_blocks) as QuestionCard['stem_blocks'])
          : [],
        anchor_ids: [],
        question_type: 'single_choice',
        grading_mode: 'exact',
        options: structuredClone(options),
        answer: [...answer],
        answer_source_kind: 'original_authored',
        answer_basis: null,
        status: 'published',
        verification: 'unchecked',
        unsure_count: 0,
        metadata: {},
        created_at: now,
        updated_at: now,
        ...access,
      }
      mockQuestions.push(question)
      touchedEntities.add(`question_card:${question.id}`)
      return { status: 200, body: decorate(persona, question) }
    }
    case 'question_group':
      return errorBody('invalid_request', 'question groups are created inside an exam set', 400)
  }
}

/** `PUT /entities/{kind}/{id}`: a direct write that takes effect immediately. */
function handleMockUpdateEntity(
  kind: ReviseEntityKind,
  id: string,
  init?: RequestInit,
): { status: number; body: unknown } {
  const persona = currentMockPersona()
  const body = JSON.parse(String(init?.body ?? '{}')) as UpdateEntityRequest
  const existing = findMockEntity(kind, id)
  if (!existing) return errorBody('not_found', `${kind} not found`, 404)
  if (hasUpdatedAt(kind) && typeof body.expected_updated_at !== 'string') {
    return errorBody('invalid_request', 'expected_updated_at is required', 400)
  }
  const gate = checkDirectWrite(persona, existing, body.expected_updated_at)
  if (!gate.ok) return errorBody(gate.code, gate.message, gate.status)
  if (!body.data || typeof body.data !== 'object' || Array.isArray(body.data)) {
    return creationError('data', 'data must be an object')
  }
  const next = applyDirectWrite(existing, body.data, new Date().toISOString())
  const errors = validateRevisedEntity(kind, next)
  if (errors.length > 0) {
    return {
      status: 422,
      body: {
        error: {
          code: 'validation_failed',
          message: 'the record failed validation',
          details: { errors },
        },
      },
    }
  }
  storeMockEntity(kind, next)
  noteAppliedWrite(kind, next, 'direct')
  return { status: 200, body: decorate(persona, next) }
}

function handleMockDeleteEntity(kind: ReviseEntityKind, id: string): { status: number; body: unknown } {
  const persona = currentMockPersona()
  const existing = findMockEntity(kind, id)
  if (!existing || !isVisibleTo(persona, existing)) return errorBody('not_found', `${kind} not found`, 404)
  if (!decorate(persona, existing).can?.delete) {
    return errorBody('forbidden', 'you cannot delete this record', 403)
  }
  touchedEntities.add(`${kind}:${id}`)
  const entities = mockEntities[kind]
  entities.splice(
    entities.findIndex((item) => item.id === id),
    1,
  )
  return { status: 200, body: { ok: true } }
}

const touchedEntities = new Set<string>()

const reviewStores: ReviewStores = {
  proposals: mockProposals,
  find: findMockEntity,
  store: storeMockEntity,
  nextId: () => `01a21714-d200-7000-8000-${String(++mockProposalCounter).padStart(12, '0')}`,
}

function persistMockState(): void {
  const entities: SavedMockState['entities'] = {}
  for (const key of touchedEntities) {
    const [kind, id] = key.split(':') as [ReviseEntityKind, string]
    const entity = findMockEntity(kind, id)
    entities[key] = entity ? { kind, data: structuredClone(entity) } : null
  }
  saveMockState({
    proposals: structuredClone(mockProposals),
    entities,
    counter: mockLibraryCounter,
    proposalCounter: mockProposalCounter,
  })
}

/** Brings back what earlier pages of this tab sent, approved or edited. */
function restoreMockState(): void {
  const saved = loadMockState()
  if (!saved) return
  mockProposals.splice(0, mockProposals.length, ...saved.proposals)
  for (const [key, record] of Object.entries(saved.entities)) {
    const [kind, id] = key.split(':') as [ReviseEntityKind, string]
    if (!isReviseEntityKind(kind)) continue
    touchedEntities.add(key)
    const entities = mockEntities[kind]
    const index = entities.findIndex((item) => item.id === id)
    if (record === null) {
      if (index >= 0) entities.splice(index, 1)
    } else if (index >= 0) entities[index] = record.data
    else entities.push(record.data)
  }
  mockLibraryCounter = Math.max(mockLibraryCounter, saved.counter)
  mockProposalCounter = Math.max(mockProposalCounter, saved.proposalCounter ?? 0)
}
restoreMockState()



// Mirrors role_caps in crates/reinforce-core/src/db/access.rs.
function mockCapsForRole(role: string): string[] {
  const base = ['read_public', 'read_own', 'write_own', 'publish', 'withdraw', 'edit_public_own', 'comment', 'upload', 'study']
  if (role === 'admin')
    return [...base, 'edit_public_any', 'review', 'verify', 'resolve_comment_any', 'delete_public', 'revert_revision', 'admin']
  if (role === 'contributor') return [...base, 'edit_public_any', 'review', 'verify', 'resolve_comment_any']
  return base
}

// Mirrors AgentPermission in crates/reinforce-core/src/db/auth.rs.
const MOCK_AGENT_PERMISSIONS = ['read', 'write', 'upload', 'publish', 'comment', 'study', 'review', 'admin'] as const

function mockInvalidPermissions(permissions: readonly string[]): string | null {
  for (const permission of permissions) {
    if (!(MOCK_AGENT_PERMISSIONS as readonly string[]).includes(permission)) return permission
  }
  return null
}

function mockChangePassword(body: string): { status: number; body: unknown } {
  const parsed = JSON.parse(body || '{}') as { current_password?: string; new_password?: string }
  const bytes = new TextEncoder().encode(parsed.new_password ?? '').length
  if (bytes < 8 || bytes > 256) {
    return errorBody('invalid_request', 'new password must be 8-256 bytes', 400)
  }
  if (parsed.current_password !== 'current-pass') {
    return errorBody('unauthorized', 'invalid current password', 401)
  }
  return { status: 200, body: { ok: true } }
}

export async function handleMockRequest(
  path: string,
  init?: RequestInit,
): Promise<{ status: number; body: unknown }> {
  const result = await routeMockRequest(path, init)
  const method = (init?.method ?? 'GET').toUpperCase()
  if (method !== 'GET' && result.status < 300) persistMockState()
  return result
}

async function routeMockRequest(
  path: string,
  init?: RequestInit,
): Promise<{ status: number; body: unknown }> {
  const method = (init?.method ?? 'GET').toUpperCase()
  const url = new URL(path, 'http://mock.local')
  const pathname = url.pathname

  // Demo switch: ?mockFail=subject_groups makes every subject-group write fail
  // with 403, so the admin page's restore-on-error path can be tried by hand.
  // The page URL's own query counts too (the app is a SPA), as does the request.
  const mockFail =
    url.searchParams.get('mockFail') ??
    (typeof window !== 'undefined' ? new URLSearchParams(window.location.search).get('mockFail') : null)
  if (
    mockFail === 'subject_groups' &&
    method !== 'GET' &&
    (pathname === '/api/subject_groups' || pathname.startsWith('/api/subject_groups/'))
  ) {
    return {
      status: 403,
      body: { error: { code: 'forbidden', message: 'mockFail: subject group writes are disabled' } },
    }
  }

  if (pathname === '/api/meta') {
    return {
      status: 200,
      body: { version: '0.2.0', auth_mode: currentMockAuthMode(), site_name: mockSettings.site_name },
    }
  }
  if (pathname === '/api/auth/status') {
    const authMode = currentMockAuthMode()
    const role = authMode === 'invite' ? (mockRoleOverride() ?? currentMockPersona().role) : 'admin'
    return {
      status: 200,
      body: { auth_mode: authMode, needs_owner_setup: false, authenticated: true, role },
    }
  }
  if (pathname === '/api/auth/session') {
    const persona = currentMockPersona()
    const headerRole = new Headers(init?.headers).has('x-mock-role') ? mockRequestRole(init) : null
    const role = mockRoleOverride() ?? headerRole ?? persona.role
    const caps = mockCapsForRole(role)
    return {
      status: 200,
      body: {
        user_id: persona.user_id,
        display_name: persona.display_name,
        role,
        caps,
        // contributor-and-up, mirroring can_submit_any_proposal/can_upload;
        // review follows the review capability; any interactive session
        // may manage its own tokens.
        can_submit_proposals: role !== 'user',
        can_review: caps.includes('review'),
        can_manage_tokens: true,
      },
    }
  }

  // Agent tokens: the plaintext is returned once, at creation only.
  if (pathname === '/api/auth/agent-tokens') {
    if (method === 'GET') {
      return {
        status: 200,
        body: {
          tokens: mockAgentTokens.map(({ token: _plaintext, ...summary }) => structuredClone(summary)),
        },
      }
    }
    if (method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}')) as CreateAgentTokenRequest
      const requestedList = Array.isArray(body.permissions) ? body.permissions : []
      const invalidPermission = mockInvalidPermissions(requestedList as string[])
      if (invalidPermission) return errorBody('invalid_request', `unknown agent permission: ${invalidPermission}`, 400)
      // Same rules as the server's agent token name and permission validation.
      const rawName = body.name?.trim() ?? ''
      if (rawName && (rawName.length > 64 || !/^[A-Za-z0-9 ._-]+$/.test(rawName))) {
        return errorBody('invalid_request', "name: must be 1-64 characters of ASCII letters, digits, spaces, '.', '_' or '-'", 400)
      }
      const requested = new Set<string>(requestedList)
      if (!requested.has('read')) return errorBody('invalid_request', 'permissions: read is required', 400)
      if (requested.has('publish') && !requested.has('write')) {
        return errorBody('invalid_request', 'permissions: publish requires write', 400)
      }
      const valid = [...MOCK_AGENT_PERMISSIONS]
      const permissions = valid.filter((permission) => requested.has(permission))
      const id = `mock-token-${++mockAccessCounter}`
      const now = new Date().toISOString()
      const record: AgentTokenSummary & { token: string } = {
        id,
        name: body.name?.trim() ? body.name.trim() : null,
        permissions: permissions as AgentTokenSummary['permissions'],
        created_at: now,
        last_used_at: null,
        token: `mock-agent-token-${mockAccessCounter}`,
      }
      mockAgentTokens = [...mockAgentTokens, record]
      return { status: 200, body: { ...structuredClone(record) } }
    }
  }
  const agentTokenMatch = /^\/api\/auth\/agent-tokens\/([^/]+)$/.exec(pathname)
  if (agentTokenMatch) {
    const id = decodeURIComponent(agentTokenMatch[1])
    const existing = mockAgentTokens.find((token) => token.id === id)
    if (!existing) return errorBody('not_found', 'agent token not found', 404)
    if (method === 'PATCH') {
      const body = JSON.parse(String(init?.body ?? '{}')) as UpdateAgentTokenRequest
      const valid = [...MOCK_AGENT_PERMISSIONS]
      if (Array.isArray(body.permissions)) {
        const invalidPermission = mockInvalidPermissions(body.permissions as string[])
        if (invalidPermission) return errorBody('invalid_request', `unknown agent permission: ${invalidPermission}`, 400)
      }
      const permissions = Array.isArray(body.permissions)
        ? valid.filter((permission) => body.permissions!.includes(permission as never))
        : [...existing.permissions]
      if (!permissions.includes('read')) permissions.unshift('read')
      const updated: AgentTokenSummary & { token: string } = {
        ...existing,
        name: body.name !== undefined ? (body.name?.trim() ? body.name.trim() : null) : existing.name,
        permissions: permissions as AgentTokenSummary['permissions'],
      }
      mockAgentTokens = mockAgentTokens.map((token) => (token.id === id ? updated : token))
      const { token: _plaintext, ...summary } = updated
      return { status: 200, body: structuredClone(summary) }
    }
    if (method === 'DELETE') {
      const before = mockAgentTokens.length
      mockAgentTokens = mockAgentTokens.filter((token) => token.id !== id)
      return { status: 200, body: { ok: true, revoked: before !== mockAgentTokens.length } }
    }
  }

  // OAuth metadata, grants and pre-registered clients (admin-only on the
  // real server; the mock serves the same shapes for the agents page).
  if (pathname === '/api/oauth/meta') {
    return {
      status: 200,
      body: { mcp_url: 'http://mock.local/mcp', dcr_enabled: true },
    }
  }
  if (pathname === '/api/oauth/grants' && method === 'GET') {
    return { status: 200, body: { grants: structuredClone(mockOAuthGrants) } }
  }
  const oauthGrantMatch = /^\/api\/oauth\/grants\/([^/]+)$/.exec(pathname)
  if (oauthGrantMatch && method === 'DELETE') {
    const id = decodeURIComponent(oauthGrantMatch[1])
    const grant = mockOAuthGrants.find((item) => item.id === id)
    if (!grant) return errorBody('not_found', 'oauth grant not found', 404)
    if (!grant.revoked_at) {
      const now = new Date().toISOString()
      mockOAuthGrants = mockOAuthGrants.map((item) =>
        item.id === id ? { ...item, revoked_at: now } : item,
      )
    }
    return { status: 200, body: { ok: true } }
  }
  if (pathname === '/api/oauth/clients') {
    if (method === 'GET') {
      return { status: 200, body: { clients: structuredClone(mockOAuthClients) } }
    }
    if (method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}')) as CreateOAuthClientRequest
      const name = body.name?.trim()
      const redirectUris = (Array.isArray(body.redirect_uris) ? body.redirect_uris : [])
        .map((uri) => String(uri).trim())
        .filter(Boolean)
      if (!name) return errorBody('invalid_request', 'client name is required', 400)
      if (redirectUris.length === 0) {
        return errorBody('invalid_request', 'at least one redirect URI is required', 400)
      }
      const clientId = `mock-client-${++mockAccessCounter}`
      const client: OAuthClient = {
        client_id: clientId,
        name,
        redirect_uris: redirectUris,
        is_dynamic: false,
        is_confidential: Boolean(body.is_confidential),
        created_at: new Date().toISOString(),
      }
      mockOAuthClients = [...mockOAuthClients, client]
      return {
        status: 200,
        body: {
          ...structuredClone(client),
          client_secret: client.is_confidential ? `mock-secret-${mockAccessCounter}` : null,
        },
      }
    }
  }
  const oauthClientMatch = /^\/api\/oauth\/clients\/([^/]+)$/.exec(pathname)
  if (oauthClientMatch && method === 'DELETE') {
    const clientId = decodeURIComponent(oauthClientMatch[1])
    const before = mockOAuthClients.length
    mockOAuthClients = mockOAuthClients.filter((client) => client.client_id !== clientId)
    if (before === mockOAuthClients.length) return errorBody('not_found', 'oauth client not found', 404)
    return { status: 200, body: { ok: true } }
  }

  const inviteCollectionMatch = /^\/api\/auth\/invites$/.exec(pathname)
  if (inviteCollectionMatch) {
    if (method === 'GET') {
      return { status: 200, body: { invites: structuredClone(mockInvites) } }
    }
    if (method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}')) as CreateInviteRequest
      const role = body.role ?? 'user'
      const expires = body.expires_in_secs ?? 86_400
      if (!['user', 'contributor', 'admin'].includes(role)) {
        return errorBody('invalid_request', 'invalid role', 400)
      }
      if (!Number.isInteger(expires) || expires < 60 || expires > 2_592_000) {
        return errorBody('invalid_request', 'expires_in_secs is out of range', 400)
      }
      const id = `mock-invite-${++mockAccessCounter}`
      const expiresAt = new Date(Date.now() + expires * 1000).toISOString()
      const code = `mock-code-${mockAccessCounter}-${Math.random().toString(36).slice(2, 10)}`
      const summary: InviteSummary = {
        id,
        role,
        token_hint: code.slice(0, 8),
        note: body.note?.trim() || null,
        created_by: '01a21714-0000-7000-8000-000000000001',
        created_at: new Date().toISOString(),
        expires_at: expiresAt,
      }
      mockInvites = [...mockInvites, summary]
      return {
        status: 200,
        body: {
          id,
          code,
          role,
          token_hint: summary.token_hint,
          note: summary.note,
          expires_at: expiresAt,
        },
      }
    }
  }
  const inviteMatch = /^\/api\/auth\/invites\/([^/]+)$/.exec(pathname)
  if (inviteMatch && method === 'DELETE') {
    const id = decodeURIComponent(inviteMatch[1])
    const before = mockInvites.length
    mockInvites = mockInvites.filter((invite) => invite.id !== id)
    return { status: 200, body: { ok: true, revoked: before !== mockInvites.length } }
  }
  if (pathname === '/api/auth/users' && method === 'GET') {
    return { status: 200, body: { users: structuredClone(mockUsers) } }
  }
  const userSessionsMatch = /^\/api\/auth\/users\/([^/]+)\/sessions$/.exec(pathname)
  if (userSessionsMatch && method === 'DELETE') {
    return { status: 200, body: { ok: true, revoked: 2 } }
  }
  const userMatch = /^\/api\/auth\/users\/([^/]+)$/.exec(pathname)
  if (userMatch) {
    const id = decodeURIComponent(userMatch[1])
    const existing = mockUsers.find((user) => user.user_id === id)
    if (!existing) return errorBody('not_found', 'user not found', 404)
    if (method === 'GET') return { status: 200, body: structuredClone(existing) }
    if (method === 'PATCH') {
      const body = JSON.parse(String(init?.body ?? '{}')) as UpdateUserRequest
      if (body.role && !['user', 'contributor', 'admin'].includes(body.role)) {
        return errorBody('invalid_request', 'invalid role', 400)
      }
      if (existing.role === 'admin' && body.role && body.role !== 'admin') {
        const admins = mockUsers.filter((u) => u.role === 'admin').length
        if (admins <= 1) return errorBody('last_admin_required', 'last admin cannot be demoted', 400)
      }
      if (body.disabled && id === existing.user_id && mockUsers.filter((u) => u.role === 'admin').length <= 1 && existing.role === 'admin') {
        return errorBody('last_admin_required', 'last admin cannot be disabled', 400)
      }
      const updated: UserAccount = {
        ...existing,
        role: body.role ?? existing.role,
        disabled_at: body.disabled === undefined ? existing.disabled_at : body.disabled ? new Date().toISOString() : null,
      }
      mockUsers = mockUsers.map((user) => (user.user_id === id ? updated : user))
      return { status: 200, body: structuredClone(updated) }
    }
  }
  if (pathname === '/api/auth/setup' && method === 'GET') {
    return { status: 200, body: { needs_setup: false, authenticated_as_admin: false } }
  }
  if (pathname === '/api/auth/setup' && method === 'POST') {
    return { status: 200, body: { user_id: '01a21714-0000-7000-8000-000000000001', role: 'admin', caps: mockCapsForRole('admin') } }
  }
  if (pathname === '/api/auth/reset-password' && method === 'POST') {
    return { status: 200, body: { ok: true } }
  }
  const adminResetMatch = /^\/api\/admin\/users\/([^/]+)\/password-reset$/.exec(pathname)
  if (adminResetMatch && method === 'POST') {
    const token = 'mock-reset-token'
    return { status: 200, body: { reset_url: '/reset-password?token=' + token, token, expires_at: new Date(Date.now() + 3600000).toISOString() } }
  }
  if (pathname.startsWith('/api/admin/users') || pathname.startsWith('/api/admin/invites')) {
    if (method === 'GET' && pathname === '/api/admin/users') return { status: 200, body: { users: structuredClone(mockUsers) } }
    if (method === 'GET' && pathname === '/api/admin/invites') return { status: 200, body: { invites: structuredClone(mockInvites) } }
  }
  if (pathname === '/api/tokens' && method === 'GET') {
    return { status: 200, body: { tokens: [] } }
  }
  if (pathname === '/api/tokens' && method === 'POST') {
    const body = JSON.parse(String(init?.body ?? '{}')) as { name?: string; permissions?: string[] }
    return { status: 200, body: { id: 'mock-token-1', name: body.name ?? null, permissions: body.permissions ?? [], created_at: new Date().toISOString(), token: 'mock-plain-token' } }
  }
  if (pathname === '/api/auth/password' && method === 'POST') {
    return mockChangePassword(String(init?.body ?? '{}'))
  }

  // Personal library (permissions v2)
  if (pathname === '/api/library/tree' && method === 'GET') {
    const publicFolders = mockSubjectGroups.map((group) => structuredClone(group))
    return {
      status: 200,
      body: buildLibraryTree(currentMockPersona(), publicFolders, mockLibraryFolders, librarySources()),
    }
  }
  if (pathname === '/api/library/folders' && method === 'POST') {
    const persona = currentMockPersona()
    const body = JSON.parse(String(init?.body ?? '{}')) as CreateLibraryFolderRequest
    const name = (body.name ?? '').trim()
    if (!name) return errorBody('invalid_request', 'name cannot be empty', 400)
    const parentId = body.parent_id ?? null
    if (
      parentId &&
      !mockLibraryFolders.some((f) => f.id === parentId && f.owner_user_id === persona.user_id)
    ) {
      return errorBody('not_found', 'parent folder not found', 404)
    }
    const now = new Date().toISOString()
    const folder: MockFolder = {
      id: mockLibraryId(),
      parent_id: parentId,
      name,
      sort_order: mockLibraryFolders.length,
      subjects: Array.from(new Set((body.subjects ?? []).map((v) => v.trim()).filter(Boolean))),
      created_at: now,
      updated_at: now,
      owner_user_id: persona.user_id,
    }
    mockLibraryFolders = [...mockLibraryFolders, folder]
    const { owner_user_id: _owner, ...wire } = folder
    return { status: 200, body: structuredClone(wire) }
  }
  const libraryFolderMatch = /^\/api\/library\/folders\/([^/]+)$/.exec(pathname)
  if (libraryFolderMatch) {
    const persona = currentMockPersona()
    const id = decodeURIComponent(libraryFolderMatch[1])
    const existing = mockLibraryFolders.find(
      (f) => f.id === id && f.owner_user_id === persona.user_id,
    )
    if (!existing) return errorBody('not_found', 'folder not found', 404)
    if (method === 'PATCH') {
      const body = JSON.parse(String(init?.body ?? '{}')) as UpdateLibraryFolderRequest
      const name = body.name === undefined ? existing.name : body.name.trim()
      if (!name) return errorBody('invalid_request', 'name cannot be empty', 400)
      const parentId = body.parent_id === undefined ? existing.parent_id : body.parent_id
      if (parentId === id) return errorBody('invalid_request', 'a folder cannot contain itself', 400)
      const updated: MockFolder = {
        ...existing,
        name,
        parent_id: parentId,
        subjects:
          body.subjects === undefined
            ? existing.subjects
            : Array.from(new Set(body.subjects.map((v) => v.trim()).filter(Boolean))),
        updated_at: new Date().toISOString(),
      }
      mockLibraryFolders = mockLibraryFolders.map((f) => (f.id === id ? updated : f))
      const { owner_user_id: _owner, ...wire } = updated
      return { status: 200, body: structuredClone(wire) }
    }
    if (method === 'DELETE') {
      // Children move up a level; content keeps its subject and stays in "mine".
      mockLibraryFolders = mockLibraryFolders
        .filter((f) => f.id !== id)
        .map((f) => (f.parent_id === id ? { ...f, parent_id: existing.parent_id } : f))
      return { status: 200, body: { ok: true } }
    }
  }
  if (pathname === '/api/entities' && method === 'POST') {
    return handleMockCreateEntity(init)
  }
  const entityMatch = /^\/api\/entities\/([^/]+)\/([^/]+)$/.exec(pathname)
  if (entityMatch && (method === 'PUT' || method === 'DELETE')) {
    const kind = decodeURIComponent(entityMatch[1])
    if (!isReviseEntityKind(kind)) return errorBody('invalid_request', 'unknown entity kind', 400)
    const id = decodeURIComponent(entityMatch[2])
    return method === 'PUT'
      ? handleMockUpdateEntity(kind, id, init)
      : handleMockDeleteEntity(kind, id)
  }

  const publishMatch = /^\/api\/entities\/([^/]+)\/([^/]+)\/publish$/.exec(pathname)
  if (publishMatch && method === 'POST') {
    const kind = decodeURIComponent(publishMatch[1])
    if (!isReviseEntityKind(kind)) return errorBody('invalid_request', 'unknown entity kind', 400)
    return publishEntity(
      currentMockPersona(),
      reviewStores,
      kind,
      decodeURIComponent(publishMatch[2]),
      new Date().toISOString(),
    )
  }

  const commentCollection = /^\/api\/entities\/([^/]+)\/([^/]+)\/comments$/.exec(pathname)
  if (commentCollection) {
    const kind = decodeURIComponent(commentCollection[1])
    if (!isReviseEntityKind(kind)) return errorBody('invalid_request', 'unknown entity kind', 400)
    const id = decodeURIComponent(commentCollection[2])
    const persona = currentMockPersona()
    const entity = findMockEntity(kind, id)
    const gate = commentGate(persona, entity)
    if (!gate.ok) return errorBody(gate.code, gate.message, gate.status)
    if (method === 'GET') {
      const threads = mockCommentStores.threads
        .filter((thread) => thread.target_kind === kind && thread.target_id === id)
        .sort((a, b) => a.created_at.localeCompare(b.created_at))
        .map((thread) => presentThread(mockCommentStores, persona, thread))
      return { status: 200, body: threads }
    }
    if (method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}')) as { anchor?: unknown; body?: unknown }
      const text = typeof body.body === 'string' ? body.body.trim() : ''
      const anchor = body.anchor as { exact?: unknown } | undefined
      if (!text) return errorBody('invalid_request', 'body cannot be empty', 400)
      if (!anchor || typeof anchor.exact !== 'string' || !anchor.exact.trim()) {
        return errorBody('invalid_request', 'anchor.exact cannot be empty', 400)
      }
      const now = new Date().toISOString()
      const normalized = {
        exact: anchor.exact,
        prefix: typeof (anchor as { prefix?: unknown }).prefix === 'string' ? (anchor as { prefix: string }).prefix : '',
        suffix: typeof (anchor as { suffix?: unknown }).suffix === 'string' ? (anchor as { suffix: string }).suffix : '',
        block_hint: typeof (anchor as { block_hint?: unknown }).block_hint === 'string' ? (anchor as { block_hint: string }).block_hint : null,
        block_ref: typeof (anchor as { block_ref?: unknown }).block_ref === 'string' ? (anchor as { block_ref: string }).block_ref : null,
      }
      const { thread } = createThread(mockCommentStores, persona, kind, id, normalized, text, now)
      return { status: 200, body: presentThread(mockCommentStores, persona, thread) }
    }
  }
  const commentThreadMatch = /^\/api\/comment-threads\/([^/]+)(?:\/(messages|resolve))?$/.exec(pathname)
  if (commentThreadMatch) {
    const threadId = decodeURIComponent(commentThreadMatch[1])
    const action = commentThreadMatch[2]
    const persona = currentMockPersona()
    const thread = mockCommentStores.threads.find((entry) => entry.id === threadId)
    if (!thread) return errorBody('not_found', 'comment thread not found', 404)
    const entity = findMockEntity(thread.target_kind as ReviseEntityKind, thread.target_id)
    const gate = commentGate(persona, entity)
    if (!gate.ok) return errorBody(gate.code, gate.message, gate.status)
    if (!action && method === 'GET') {
      return { status: 200, body: presentThread(mockCommentStores, persona, thread) }
    }
    if (action === 'messages' && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}')) as { body?: unknown }
      const text = typeof body.body === 'string' ? body.body.trim() : ''
      if (!text) return errorBody('invalid_request', 'body cannot be empty', 400)
      const message = appendMessage(mockCommentStores, persona, thread.id, text, new Date().toISOString())
      if (!message) return errorBody('not_found', 'comment thread not found', 404)
      return { status: 200, body: presentThread(mockCommentStores, persona, thread) }
    }
    if (action === 'resolve' && method === 'POST') {
      if (!entity || !canResolve(persona, mockCommentStores, thread, entity)) {
        return errorBody('forbidden', 'you cannot change this thread', 403)
      }
      const body = JSON.parse(String(init?.body ?? '{}')) as { resolved?: unknown }
      resolveThread(thread, persona, body.resolved !== false, new Date().toISOString())
      return { status: 200, body: presentThread(mockCommentStores, persona, thread) }
    }
  }
  const commentMessageMatch = /^\/api\/comment-messages\/([^/]+)$/.exec(pathname)
  if (commentMessageMatch && (method === 'PATCH' || method === 'DELETE')) {
    const messageId = decodeURIComponent(commentMessageMatch[1])
    const persona = currentMockPersona()
    const message = mockCommentStores.messages.find((entry) => entry.id === messageId)
    if (!message) return errorBody('not_found', 'comment not found', 404)
    const thread = mockCommentStores.threads.find((entry) => entry.id === message.thread_id)
    if (!thread) return errorBody('not_found', 'comment thread not found', 404)
    const entity = findMockEntity(thread.target_kind as ReviseEntityKind, thread.target_id)
    const gate = commentGate(persona, entity)
    if (!gate.ok) return errorBody(gate.code, gate.message, gate.status)
    if (!isCommentAuthor(persona, message)) return errorBody('forbidden', 'you can only change your own comment', 403)
    if (method === 'PATCH') {
      const body = JSON.parse(String(init?.body ?? '{}')) as { body?: unknown }
      const text = typeof body.body === 'string' ? body.body.trim() : ''
      if (!text) return errorBody('invalid_request', 'body cannot be empty', 400)
      message.body = text
      message.updated_at = new Date().toISOString()
      return { status: 200, body: presentThread(mockCommentStores, persona, thread) }
    }
    mockCommentStores.messages.splice(mockCommentStores.messages.indexOf(message), 1)
    if (!mockCommentStores.messages.some((entry) => entry.thread_id === thread.id)) {
      mockCommentStores.threads.splice(mockCommentStores.threads.indexOf(thread), 1)
      return { status: 200, body: { ok: true } }
    }
    return { status: 200, body: presentThread(mockCommentStores, persona, thread) }
  }

  const versionCollection = /^\/api\/entities\/([^/]+)\/([^/]+)\/versions$/.exec(pathname)
  if (versionCollection && method === 'GET') {
    const kind = decodeURIComponent(versionCollection[1])
    if (!isReviseEntityKind(kind)) return errorBody('invalid_request', 'unknown entity kind', 400)
    const id = decodeURIComponent(versionCollection[2])
    const persona = currentMockPersona()
    const entity = findMockEntity(kind, id)
    if (!entity || !isVisibleTo(persona, entity)) return errorBody('not_found', `${kind} not found`, 404)
    return { status: 200, body: listVersions(mockVersionStores, kind, id) }
  }
  const versionRestore = /^\/api\/entities\/([^/]+)\/([^/]+)\/versions\/(\d+)\/restore$/.exec(pathname)
  if (versionRestore && method === 'POST') {
    const kind = decodeURIComponent(versionRestore[1])
    if (!isReviseEntityKind(kind)) return errorBody('invalid_request', 'unknown entity kind', 400)
    const id = decodeURIComponent(versionRestore[2])
    const target = Number(versionRestore[3])
    const persona = currentMockPersona()
    const restoreCheck = restoreGate(persona)
    if (!restoreCheck.ok) return errorBody(restoreCheck.code, restoreCheck.message, restoreCheck.status)
    const entity = findMockEntity(kind, id)
    if (!entity || !isVisibleTo(persona, entity)) return errorBody('not_found', `${kind} not found`, 404)
    const snapshot = findVersion(mockVersionStores, kind, id, target)
    if (!snapshot) return errorBody('not_found', 'version not found', 404)
    const body = JSON.parse(String(init?.body ?? '{}')) as { expected_updated_at?: unknown }
    const current = entity as { updated_at?: string }
    if (current.updated_at !== undefined) {
      if (typeof body.expected_updated_at !== 'string') return errorBody('invalid_request', 'expected_updated_at is required', 400)
      if (body.expected_updated_at !== current.updated_at) return errorBody('conflict', 'the record changed since it was loaded', 409)
    }
    const restored = structuredClone(snapshot.data)
    const now = new Date().toISOString()
    if ('updated_at' in restored) (restored as { updated_at: string }).updated_at = now === (entity as { updated_at?: string }).updated_at ? new Date(Date.parse(now) + 1).toISOString() : now
    storeMockEntity(kind, restored)
    noteAppliedWrite(kind, restored, 'restore', target)
    return { status: 200, body: decorate(persona, restored) }
  }

  const reviseMatch = /^\/api\/entities\/([^/]+)\/([^/]+)\/revise$/.exec(pathname)
  if (reviseMatch && method === 'POST') {
    const kind = decodeURIComponent(reviseMatch[1])
    if (!isReviseEntityKind(kind)) {
      return errorBody('invalid_request', 'unknown entity kind', 400)
    }
    return handleMockReviseEntity(kind, decodeURIComponent(reviseMatch[2]), init)
  }

  // Notes
  if (pathname === '/api/notes') {
    const subject = url.searchParams.get('subject')
    const items = subject ? mockNotes.filter((n) => n.subject === subject) : mockNotes
    return { status: 200, body: visibleList(items) }
  }
  const noteEdgesMatch = pathname.match(/^\/api\/notes\/([^/]+)\/edges$/)
  if (noteEdgesMatch && method === 'GET') {
    const found = mockNotes.find((n) => n.id === noteEdgesMatch[1])
    if (!found) {
      return { status: 404, body: { error: { code: 'not_found', message: 'note not found' } } }
    }
    const outlineIds = collectMockOutlineCardIds(found.outline)
    const edges = MOCK_EDGES.filter(
      (e) =>
        e.from.kind === 'card' &&
        e.to.kind === 'card' &&
        outlineIds.has(e.from.id) &&
        outlineIds.has(e.to.id),
    )
    return { status: 200, body: structuredClone(edges) }
  }
  const noteViewSettingsMatch = pathname.match(/^\/api\/notes\/([^/]+)\/view_settings$/)
  if (noteViewSettingsMatch && method === 'PUT') {
    const found = mockNotes.find((n) => n.id === noteViewSettingsMatch[1])
    if (!found) {
      return { status: 404, body: { error: { code: 'not_found', message: 'note not found' } } }
    }
    const rawBody = String(init?.body ?? '{}')
    if (new TextEncoder().encode(rawBody).length > 256 * 1024) {
      return {
        status: 400,
        body: {
          error: {
            code: 'invalid_request',
            message: 'view_settings: payload exceeds 256 KiB',
            details: { fields: [{ field: 'view_settings', message: 'payload exceeds 256 KiB' }] },
          },
        },
      }
    }
    const parsed = JSON.parse(rawBody) as UpdateNoteViewSettingsRequest
    const canvas = parsed.canvas
    const outlineIds = collectMockOutlineCardIds(found.outline)
    if (
      !canvas ||
      canvas.version !== 1 ||
      !Number.isFinite(canvas.viewport.zoom) ||
      canvas.viewport.zoom < 0.1 ||
      canvas.viewport.zoom > 4 ||
      canvas.nodes.length > 2000 ||
      canvas.nodes.some(
        (n) =>
          !outlineIds.has(n.card_id) ||
          !Number.isFinite(n.x) ||
          !Number.isFinite(n.y) ||
          !Number.isFinite(n.w) ||
          !Number.isFinite(n.h) ||
          n.w <= 0 ||
          n.h <= 0,
      )
    ) {
      return {
        status: 400,
        body: {
          error: {
            code: 'invalid_request',
            message: 'canvas: invalid canvas view settings',
          },
        },
      }
    }
    found.view_settings = {
      ...found.view_settings,
      canvas: structuredClone(canvas),
    }
    found.updated_at = new Date().toISOString()
    return { status: 200, body: structuredClone(found) }
  }
  const noteMatch = pathname.match(/^\/api\/notes\/([^/]+)$/)
  if (noteMatch) {
    return visibleOne(
      mockNotes.find((n) => n.id === noteMatch[1]),
      'note',
    )
  }

  // Knowledge cards
  if (pathname === '/api/knowledge_cards') {
    const subject = url.searchParams.get('subject')
    const items = subject
      ? mockKnowledgeCards.filter((c) => c.subject === subject)
      : mockKnowledgeCards
    return { status: 200, body: visibleList(items) }
  }
  const cardQuestionsMatch = pathname.match(/^\/api\/knowledge_cards\/([^/]+)\/questions$/)
  if (cardQuestionsMatch && method === 'GET') {
    const cardId = decodeURIComponent(cardQuestionsMatch[1])
    const matched = mockQuestions.filter(
      (q) =>
        q.options.some((o) => o.linked_card_ids.includes(cardId)) ||
        q.stem_blocks.some(
          (b) =>
            b.type === 'interactive_pins' &&
            b.pins.some((p) => p.linked_card_id === cardId),
        ),
    )
    const question_ids = matched.map((q) => q.id)
    return { status: 200, body: { question_ids, count: question_ids.length } }
  }
  const cardMatch = pathname.match(/^\/api\/knowledge_cards\/([^/]+)$/)
  if (cardMatch) {
    return visibleOne(
      mockKnowledgeCards.find((c) => c.id === cardMatch[1]),
      'knowledge card',
    )
  }

  // Subject Groups (Nested)
  if (pathname === '/api/subject_groups' && method === 'GET') {
    return { status: 200, body: structuredClone(mockSubjectGroups) }
  }
  if (pathname === '/api/subject_groups' && method === 'POST') {
    const body = JSON.parse(String(init?.body ?? '{}')) as CreateSubjectGroupRequest
    const name = (body.name ?? '').trim()
    if (!name) {
      return {
        status: 400,
        body: { error: { code: 'invalid_request', message: 'name cannot be empty' } },
      }
    }
    if (body.parent_id && !mockSubjectGroups.some((g) => g.id === body.parent_id)) {
      return {
        status: 404,
        body: { error: { code: 'not_found', message: 'parent subject group not found' } },
      }
    }
    const now = new Date().toISOString()
    const created: SubjectGroup = {
      id: `01a21714-c98d-7000-8000-${String(++mockGroupCounter).padStart(12, '0')}`,
      parent_id: body.parent_id ?? null,
      name,
      sort_order: body.sort_order ?? 0,
      subjects: Array.from(new Set(body.subjects ?? [])).sort(),
      created_at: now,
      updated_at: now,
    }
    mockSubjectGroups = [...mockSubjectGroups, created]
    return { status: 200, body: structuredClone(created) }
  }
  const subjectGroupMatch = pathname.match(/^\/api\/subject_groups\/([^/]+)$/)
  if (subjectGroupMatch) {
    const gid = decodeURIComponent(subjectGroupMatch[1])
    const existing = mockSubjectGroups.find((g) => g.id === gid)
    if (!existing) {
      return {
        status: 404,
        body: { error: { code: 'not_found', message: 'subject group not found' } },
      }
    }
    if (method === 'PATCH') {
      const body = JSON.parse(String(init?.body ?? '{}')) as UpdateSubjectGroupRequest
      const nextParent = body.parent_id !== undefined ? body.parent_id : existing.parent_id
      if (nextParent && isDescendantOrSelf(mockSubjectGroups, nextParent, gid)) {
        return {
          status: 400,
          body: { error: { code: 'invalid_request', message: 'parent_id creates a cycle' } },
        }
      }
      const updated: SubjectGroup = {
        ...existing,
        parent_id: nextParent,
        name: body.name !== undefined ? body.name.trim() || existing.name : existing.name,
        sort_order: body.sort_order !== undefined ? body.sort_order : existing.sort_order,
        subjects:
          body.subjects !== undefined
            ? Array.from(new Set(body.subjects)).sort()
            : existing.subjects,
        updated_at: new Date().toISOString(),
      }
      mockSubjectGroups = mockSubjectGroups.map((g) => (g.id === gid ? updated : g))
      return { status: 200, body: structuredClone(updated) }
    }
    if (method === 'DELETE') {
      const toRemove = new Set<string>([gid])
      let changed = true
      while (changed) {
        changed = false
        for (const g of mockSubjectGroups) {
          if (g.parent_id && toRemove.has(g.parent_id) && !toRemove.has(g.id)) {
            toRemove.add(g.id)
            changed = true
          }
        }
      }
      mockSubjectGroups = mockSubjectGroups.filter((g) => !toRemove.has(g.id))
      return { status: 200, body: { ok: true } }
    }
  }

  // Question Groups
  if (pathname === '/api/question_groups' && method === 'GET') {
    const examSetId = url.searchParams.get('exam_set_id')
    const items = examSetId
      ? mockQuestionGroups.filter((g) => g.exam_set_id === examSetId)
      : mockQuestionGroups
    return { status: 200, body: visibleList(items) }
  }
  const qGroupMatch = pathname.match(/^\/api\/question_groups\/([^/]+)$/)
  if (qGroupMatch && method === 'GET') {
    return visibleOne(
      mockQuestionGroups.find((g) => g.id === qGroupMatch[1]),
      'question group',
    )
  }

  // Questions
  if (pathname === '/api/questions') {
    const subject = url.searchParams.get('subject')
    const items = subject ? mockQuestions.filter((q) => q.subject === subject) : mockQuestions
    return { status: 200, body: visibleList(limitedPage(items, url)) }
  }
  const qMatch = pathname.match(/^\/api\/questions\/([^/]+)$/)
  if (qMatch) {
    return visibleOne(
      mockQuestions.find((q) => q.id === qMatch[1]),
      'question card',
    )
  }

  // Exam sets
  if (pathname === '/api/exam_sets') {
    return { status: 200, body: visibleList(mockExamSets) }
  }
  const examMatch = pathname.match(/^\/api\/exam_sets\/([^/]+)$/)
  if (examMatch) {
    return visibleOne(
      mockExamSets.find((e) => e.id === examMatch[1]),
      'exam set',
    )
  }

  // Search
  if (pathname === '/api/search') {
    const q = (url.searchParams.get('q') ?? '').trim().toLowerCase()
    const results: SearchHit[] = []
    const searcher = currentMockPersona()
    for (const c of mockKnowledgeCards) {
      if (!isVisibleTo(searcher, c)) continue
      if (c.title.toLowerCase().includes(q) || c.topics.some((t) => t.toLowerCase().includes(q))) {
        results.push({ kind: 'knowledge_card', id: c.id, title: c.title })
      }
    }
    for (const n of mockNotes) {
      if (!isVisibleTo(searcher, n)) continue
      if (n.title.toLowerCase().includes(q) || n.subject.toLowerCase().includes(q)) {
        results.push({ kind: 'note', id: n.id, title: n.title })
      }
    }
    for (const item of mockQuestions) {
      if (!isVisibleTo(searcher, item)) continue
      const text = item.stem_blocks
        .map((b) => (b.type === 'markdown' ? b.text : ''))
        .join(' ')
        .toLowerCase()
      if (text.includes(q)) {
        results.push({ kind: 'question_card', id: item.id, title: item.stem_blocks })
      }
    }
    // The paper search answers notes, cards and questions; matching exam sets
    // and question groups here lets a reader try those two links in development.
    for (const exam of mockExamSets) {
      if (!isVisibleTo(searcher, exam)) continue
      if (exam.title.toLowerCase().includes(q)) {
        results.push({ kind: 'exam_set', id: exam.id, title: exam.title })
      }
    }
    for (const group of mockQuestionGroups) {
      if (!isVisibleTo(searcher, group)) continue
      const title = group.title ?? ''
      if (title.toLowerCase().includes(q)) {
        results.push({ kind: 'question_group', id: group.id, title: group.title })
      }
    }
    return { status: 200, body: results }
  }

  // Graph
  const graphMatch = pathname.match(/^\/api\/graph\/([^/]+)\/([^/]+)\/neighbors$/)
  if (graphMatch) {
    const key = `${graphMatch[1]}:${graphMatch[2]}`
    return { status: 200, body: MOCK_GRAPH[key] ?? [] }
  }

  // One-time upload URLs (tickets), the same shape as the server routes. The
  // browser session role decides, so a dev inspecting a permission state sees
  // the refusal the real server would give.
  if (pathname === '/api/resources/upload-tickets') {
    if (method !== 'POST') {
      return errorBody('method_not_allowed', 'method not allowed', 405)
    }
    const body = JSON.parse(String(init?.body ?? '{}')) as UploadTicketRequest
    return mintMockUploadTicket({ role: mockRoleOverride() ?? mockRequestRole(init), body })
  }
  const uploadTicketMatch = pathname.match(/^\/api\/resources\/upload-tickets\/([^/]+)$/)
  if (uploadTicketMatch) {
    const file = init?.body instanceof Blob ? init.body : null
    return redeemMockUploadTicket({
      role: mockRoleOverride() ?? mockRequestRole(init),
      secret: decodeURIComponent(uploadTicketMatch[1] ?? ''),
      file,
    })
  }

  // Resources & anchors
  const resMatch = pathname.match(/^\/api\/resources\/([^/]+)$/)
  if (resMatch) {
    const found = MOCK_RESOURCES.find((r) => r.id === resMatch[1])
    return found
      ? { status: 200, body: found }
      : { status: 404, body: { error: { code: 'not_found', message: 'resource not found' } } }
  }
  const anchorMatch = pathname.match(/^\/api\/anchors\/([^/]+)$/)
  if (anchorMatch) {
    const found = MOCK_ANCHORS.find((a) => a.id === anchorMatch[1])
    return found
      ? { status: 200, body: found }
      : { status: 404, body: { error: { code: 'not_found', message: 'anchor not found' } } }
  }

  if (pathname === '/api/settings') {
    if (method === 'PUT') {
      const payload = JSON.parse(String(init?.body)) as { review_required?: boolean; site_name?: string | null }
      if (payload.site_name !== undefined) {
        const trimmed = payload.site_name?.trim() ?? ''
        if (trimmed.length > 60) {
          return errorBody('invalid_request', 'site_name: must be at most 60 characters', 400)
        }
        mockSettings = { ...mockSettings, site_name: trimmed ? trimmed : null }
      }
      if (payload.review_required !== undefined) {
        mockSettings = { ...mockSettings, review_required: payload.review_required }
      }
    }
    return { status: 200, body: mockSettings }
  }

  // Study endpoints
  if (pathname === '/api/study/weakness') {
    const scopedSubjects = normalizeSubjects(url.searchParams.getAll('subject'))
    const cardsById = new Map(mockKnowledgeCards.map((card) => [card.id, card]))
    const questionsById = new Map(mockQuestions.map((question) => [question.id, question]))
    return {
      status: 200,
      body: filterMockWeakness(
        MOCK_WEAKNESS,
        scopedSubjects.length > 0 ? scopedSubjects : undefined,
        cardsById,
        questionsById,
      ),
    }
  }
  if (pathname === '/api/study/attempts') {
    return { status: 200, body: [] }
  }
  if (pathname === '/api/study/scheduling') {
    return { status: 200, body: null }
  }

  if (pathname === '/api/study/sessions' && method === 'POST') {
    const body = JSON.parse(String(init?.body ?? '{}')) as CreateSessionRequest
    let allowedSubjects: Set<string> | null = null
    if (body.subject_group_id) {
      allowedSubjects = new Set(resolveGroupSubjects(mockSubjectGroups, body.subject_group_id))
    } else if (body.subject) {
      allowedSubjects = new Set([body.subject])
    }

    const learner = currentMockPersona()
    const mockQuestions = mockQuestionStore.filter((q) => isVisibleTo(learner, q))
    let pool: QuestionCard[] = []
    if (body.question_ids?.length) {
      const wanted = new Set(body.question_ids)
      pool = mockQuestions.filter((q) => wanted.has(q.id))
    } else if (body.mode === 'practical_exam') {
      pool = mockQuestions.filter((q) =>
        ['pin_identify', 'pin_locate', 'image_qa'].includes(q.question_type),
      )
    } else if (body.mode === 'full_exam') {
      if (body.exam_set_id) {
        pool = mockQuestions.filter((q) => q.exam_set_id === body.exam_set_id).sort(
          (a, b) => (a.question_no ?? 0) - (b.question_no ?? 0),
        )
      } else {
        pool = [...mockQuestions].sort((a, b) => (a.question_no ?? 999) - (b.question_no ?? 999))
      }
    } else if (body.mode === 'topic_drill' && body.knowledge_card_ids?.length) {
      const wanted = new Set(body.knowledge_card_ids)
      pool = mockQuestions.filter((q) =>
        q.options.some((o) => o.linked_card_ids.some((id) => wanted.has(id))) ||
        q.stem_blocks.some(
          (b) =>
            b.type === 'interactive_pins' &&
            b.pins.some((p) => p.linked_card_id && wanted.has(p.linked_card_id)),
        ),
      )
      if (pool.length === 0) pool = mockQuestions.slice(0, 3)
    } else if (body.mode === 'weakness_drill') {
      pool = mockQuestions.slice(0, 3)
    } else {
      pool = mockQuestions.slice(0, body.options?.question_limit ?? 6)
    }

    if (allowedSubjects) {
      pool = pool.filter((q) => allowedSubjects!.has(q.subject))
    }

    const id = `mock-session-${sessionCounter++}`
    const now = Date.now()
    const initialState: SessionState =
      pool.length === 0 ? { status: 'submitted' } : { status: 'in_progress', index: 0 }
    const session: MockSession = {
      id,
      mode: body.mode,
      questions: pool,
      state: initialState,
      deferGrading: body.mode === 'full_exam',
      affectsScheduling: body.options?.affects_scheduling ?? true,
      pinRadius: body.options?.pin_radius ?? 0.08,
      secondsPerQuestion: body.mode === 'practical_exam' ? (body.options?.seconds_per_question ?? 30) : null,
      totalTimeSecs: body.mode === 'full_exam' ? (body.options?.total_time_secs ?? null) : null,
      questionStartedAt: now,
      questionElapsedMs: 0,
      totalStartedAt: now,
      totalElapsedMs: 0,
      answers: [],
      graded: [],
    }
    sessions.set(id, session)
    return {
      status: 200,
      body: {
        session_id: id,
        state: toWireState(session.state),
        question_count: session.questions.length,
      },
    }
  }

  const sessMatch = pathname.match(/^\/api\/study\/sessions\/([^/]+)(?:\/([^/]+))?$/)
  if (sessMatch) {
    const id = sessMatch[1]
    const action = sessMatch[2]
    const s = sessions.get(id)
    if (!s) {
      return { status: 404, body: { error: { code: 'not_found', message: 'quiz session not found' } } }
    }

    if (!action && method === 'GET') {
      const q =
        s.state.status === 'in_progress' ||
        s.state.status === 'paused' ||
        s.state.status === 'expired'
          ? s.questions[s.state.index]
          : null
      const gradedIndices = new Set(s.graded.map((g) => g.record.index))
      const question_groups: Record<string, QuestionGroup> = {}
      const exam_sets: Record<string, ExamSetMeta> = {}
      for (const item of s.questions) {
        if (item.question_group_id && !question_groups[item.question_group_id]) {
          const found = mockQuestionGroups.find((g) => g.id === item.question_group_id)
          if (found) question_groups[found.id] = structuredClone(found)
        }
        if (item.exam_set_id && !exam_sets[item.exam_set_id]) {
          const found = mockExamSets.find((e) => e.id === item.exam_set_id)
          if (found) {
            exam_sets[found.id] = {
              id: found.id,
              title: found.title,
              exam_year: found.exam_year,
              subject: found.subject,
            }
          }
        }
      }
      return {
        status: 200,
        body: {
          session_id: s.id,
          mode: s.mode,
          state: toWireState(s.state),
          question: q ? stripSecretFields(q) : null,
          question_count: s.questions.length,
          questions: s.questions.map((item, idx) =>
            gradedIndices.has(idx) ? structuredClone(item) : stripSecretFields(item),
          ),
          question_groups,
          exam_sets,
          answers: structuredClone(s.answers),
          graded: structuredClone(s.graded),
        },
      }
    }

    if (action === 'select' && method === 'POST') {
      const payload = JSON.parse(String(init?.body ?? '{}')) as { index?: number }
      const targetIndex = Number(payload.index)
      if (!Number.isInteger(targetIndex) || targetIndex < 0 || targetIndex >= s.questions.length) {
        return {
          status: 400,
          body: { error: { code: 'invalid_request', message: 'invalid question index' } },
        }
      }
      if (s.state.status === 'in_progress') {
        s.state = { status: 'in_progress', index: targetIndex }
        s.questionStartedAt = Date.now()
        s.questionElapsedMs = 0
      } else if (s.state.status === 'paused') {
        s.state = { status: 'paused', index: targetIndex }
      }
      const nextQ = s.questions[targetIndex] ?? null
      return {
        status: 200,
        body: {
          state: toWireState(s.state),
          question: nextQ ? stripSecretFields(nextQ) : null,
        },
      }
    }

    if (action === 'pause' && method === 'POST') {
      if (s.state.status === 'in_progress') {
        const now = Date.now()
        s.questionElapsedMs += now - s.questionStartedAt
        s.totalElapsedMs += now - s.totalStartedAt
        s.state = { status: 'paused', index: s.state.index }
      }
      return { status: 200, body: { state: toWireState(s.state) } }
    }

    if (action === 'resume' && method === 'POST') {
      if (s.state.status === 'paused') {
        const now = Date.now()
        s.questionStartedAt = now
        s.totalStartedAt = now
        s.state = { status: 'in_progress', index: s.state.index }
      }
      return { status: 200, body: { state: toWireState(s.state) } }
    }

    if (action === 'tick' && method === 'POST') {
      if (s.state.status !== 'in_progress') {
        return { status: 200, body: 'None' }
      }
      const now = Date.now()
      const idx = s.state.index
      if (s.totalTimeSecs !== null) {
        const totalElapsed = s.totalElapsedMs + (now - s.totalStartedAt)
        if (totalElapsed >= s.totalTimeSecs * 1000) {
          s.state = { status: 'expired', index: idx }
          return { status: 200, body: { SessionExpired: { index: idx } } }
        }
      }
      if (s.secondsPerQuestion !== null) {
        if (s.answers.some((a) => a.index === idx)) {
          return { status: 200, body: 'None' }
        }
        const qElapsed = s.questionElapsedMs + (now - s.questionStartedAt)
        if (qElapsed >= s.secondsPerQuestion * 1000) {
          const question = s.questions[idx]
          const record: AnswerRecord = {
            index: idx,
            question_id: question.id,
            submission: { kind: 'timed_out' },
            confidence: 'guessed',
            duration_ms: s.secondsPerQuestion * 1000,
            created_at: new Date().toISOString(),
            timed_out: true,
          }
          const outcome = gradeQuestion(
            question,
            { submission: { kind: 'timed_out' }, confidence: 'guessed' },
            s.pinRadius,
            s.affectsScheduling,
          )
          const graded: GradedAnswer = { record, outcome }
          s.answers.push(record)
          s.graded.push(graded)
          const next = idx + 1
          s.state = next < s.questions.length ? { status: 'in_progress', index: next } : { status: 'submitted' }
          s.questionStartedAt = now
          s.questionElapsedMs = 0
          return {
            status: 200,
            body: { QuestionTimedOut: { index: idx, graded }, revealed_question: structuredClone(question) },
          }
        }
      }
      return { status: 200, body: 'None' }
    }

    if (action === 'answers' && method === 'POST') {
      if (s.state.status !== 'in_progress') {
        return {
          status: 400,
          body: { error: { code: 'invalid_request', message: 'no question is in progress' } },
        }
      }
      const payload = JSON.parse(String(init?.body ?? '{}')) as QuizAnswer
      const explicitIndex = typeof payload.index === 'number'
      const idx = explicitIndex ? payload.index! : s.state.index
      const question = s.questions[idx]
      if (!question) {
        return {
          status: 400,
          body: { error: { code: 'invalid_request', message: 'question index out of range' } },
        }
      }
      const now = Date.now()
      const durationMs = s.questionElapsedMs + (now - s.questionStartedAt)
      const record: AnswerRecord = {
        index: idx,
        question_id: question.id,
        submission: payload.submission,
        confidence: payload.confidence,
        duration_ms: durationMs,
        created_at: new Date().toISOString(),
        timed_out: false,
      }
      const outcome = gradeQuestion(question, payload, s.pinRadius, s.affectsScheduling)
      const existingAnsIdx = s.answers.findIndex((a) => a.index === idx)
      if (existingAnsIdx >= 0) s.answers[existingAnsIdx] = record
      else s.answers.push(record)

      if (!s.deferGrading) {
        const existingGradedIdx = s.graded.findIndex((g) => g.record.index === idx)
        if (existingGradedIdx >= 0) s.graded[existingGradedIdx] = { record, outcome }
        else s.graded.push({ record, outcome })
      }
      if (!explicitIndex) {
        const next = idx + 1
        s.state = next < s.questions.length ? { status: 'in_progress', index: next } : { status: 'submitted' }
        s.questionStartedAt = now
        s.questionElapsedMs = 0
      }
      return {
        status: 200,
        body: {
          state: toWireState(s.state),
          index: idx,
          grading: s.deferGrading ? null : outcome,
          revealed_question: s.deferGrading ? null : structuredClone(question),
        },
      }
    }

    if (action === 'finish' && method === 'POST') {
      if (s.deferGrading && s.graded.length < s.answers.length) {
        s.graded = s.answers.map((record) => {
          const question = s.questions[record.index]
          const outcome = gradeQuestion(
            question,
            { submission: record.submission, confidence: record.confidence },
            s.pinRadius,
            s.affectsScheduling,
          )
          return { record, outcome }
        })
      }
      s.state = { status: 'submitted' }
      return {
        status: 200,
        body: {
          attempts_written: s.graded.length,
          score: computeScore(s),
          graded: s.graded,
          revealed_questions: structuredClone(s.questions),
        },
      }
    }

    if (action === 'score' && method === 'GET') {
      return {
        status: 200,
        body: {
          score: computeScore(s),
          graded_count: s.graded.length,
        },
      }
    }
  }

  // Proposals & Triage
  if (pathname === '/api/proposals' && method === 'GET') {
    return listRequests(
      currentMockPersona(),
      reviewStores,
      url.searchParams.get('status') ?? 'pending',
      url.searchParams.get('mine') === 'true',
    )
  }

  const propOpMatch = pathname.match(/^\/api\/proposals\/([^/]+)\/operations\/(\d+)$/)
  if (propOpMatch && method === 'PATCH') {
    const [, propId, idxStr] = propOpMatch
    const opIndex = Number(idxStr)
    const proposal = mockProposals.find((p) => p.id === propId)
    if (!proposal) {
      return { status: 404, body: { error: { code: 'not_found', message: 'proposal not found' } } }
    }
    if (proposal.status !== 'pending') {
      return {
        status: 409,
        body: { error: { code: 'conflict', message: 'only a pending proposal can be edited' } },
      }
    }
    const op = proposal.payload.operations[opIndex]
    if (!op) {
      return {
        status: 404,
        body: { error: { code: 'not_found', message: 'operation index out of range' } },
      }
    }
    const body = JSON.parse(String(init?.body ?? '{}')) as UpdateOperationRequest
    const candidate = structuredClone(proposal)
    candidate.payload.operations[opIndex] = {
      ...op,
      data: body.data,
    } as BatchOperation
    const errors = validateMockProposal(candidate)
    if (errors.length > 0) {
      return {
        status: 422,
        body: {
          error: {
            code: 'validation_failed',
            message: 'batch validation failed',
            details: { errors },
          },
        },
      }
    }
    proposal.payload.operations[opIndex] = candidate.payload.operations[opIndex]
    proposal.updated_at = new Date().toISOString()
    return { status: 200, body: structuredClone(proposal) }
  }

  const propActionMatch = pathname.match(/^\/api\/proposals\/([^/]+)(?:\/([^/]+))?$/)
  if (propActionMatch) {
    const [, propId, action] = propActionMatch
    const proposal = mockProposals.find((p) => p.id === propId)
    if (!proposal) {
      return { status: 404, body: { error: { code: 'not_found', message: 'proposal not found' } } }
    }

    const persona = currentMockPersona()
    if (!canReadRequest(persona, proposal)) {
      return { status: 404, body: { error: { code: 'not_found', message: 'proposal not found' } } }
    }
    const now = new Date().toISOString()
    const requestBody = () => JSON.parse(String(init?.body ?? '{}')) as Record<string, unknown>

    if (!action && method === 'GET') {
      return { status: 200, body: presentProposal(proposal, reviewStores) }
    }
    if (action === 'approve' && method === 'POST') {
      return approveRequest(persona, reviewStores, proposal, requestBody(), now, validateMockProposal)
    }
    if (action === 'reject' && method === 'POST') {
      return rejectRequest(persona, reviewStores, proposal, requestBody(), now)
    }
    if (action === 'withdraw' && method === 'POST') {
      return withdrawRequest(persona, reviewStores, proposal, now)
    }

    if (action === 'pins' && method === 'PATCH') {
      if (proposal.status !== 'pending') {
        return {
          status: 409,
          body: { error: { code: 'conflict', message: 'only a pending proposal can be adjusted' } },
        }
      }
      const body = JSON.parse(String(init?.body ?? '{}')) as AdjustPinsRequest
      const adjusted = applyPinAdjustments(proposal.payload.operations, body)
      if (adjusted === 0) {
        return {
          status: 400,
          body: {
            error: {
              code: 'invalid_request',
              message: 'pins: no matching interactive pin was found in the proposal',
            },
          },
        }
      }
      proposal.updated_at = new Date().toISOString()
      return { status: 200, body: { id: proposal.id, adjusted } }
    }
  }

  return { status: 404, body: { error: { code: 'not_found', message: `unknown mock path ${pathname}` } } }
}

export async function handleMockBlobRequest(
  path: string,
  init?: RequestInit,
): Promise<{
  status: number
  blob?: Blob
  filename?: string
  contentType?: string
  errorBody?: unknown
}> {
  const method = (init?.method ?? 'GET').toUpperCase()
  const url = new URL(path, 'http://mock.local')

  if (url.pathname === '/api/export' && method === 'POST') {
    const body = JSON.parse(String(init?.body ?? '{}')) as ExportRequest
    if (body.scope.kind === 'weakness' && body.scope.threshold > 0.9) {
      return {
        status: 422,
        errorBody: {
          error: {
            code: 'empty_export',
            message: 'No study items exceed the selected weakness threshold.',
          },
        },
      }
    }
    const { scope } = body
    const scopeLabel =
      scope.kind === 'note'
        ? `Note: ${MOCK_NOTES.find((n) => n.id === scope.note_id)?.title ?? scope.note_id}`
        : scope.kind === 'subject'
          ? `Subject: ${scope.subject}`
          : `Weakness >= ${Math.round(scope.threshold * 100)}%`

    if (body.format === 'pdf') {
      const preset = body.preset ?? 'standard'
      const blob = buildMinimalPdf(
        `Reinforce Study Sheet (${preset})`,
        `${scopeLabel} | Deep link base: ${body.web_base_url ?? 'reinforce://'}`,
      )
      return {
        status: 200,
        blob,
        filename: `reinforce-${body.scope.kind}-${preset}.pdf`,
        contentType: 'application/pdf',
      }
    }

    const mdContent = [
      '---',
      'generator: reinforce-mock',
      `scope: ${scopeLabel}`,
      '---',
      '',
      '# Reinforce Export',
      '',
      `Scope: ${scopeLabel}`,
      '',
      ...mockKnowledgeCards.map((c) => `## ${c.title}\n\nSubject: ${c.subject}\n`),
    ].join('\n')
    const blob = buildMinimalZip('reinforce-export.md', mdContent)
    return {
      status: 200,
      blob,
      filename: `reinforce-${body.scope.kind}-markdown.zip`,
      contentType: 'application/zip',
    }
  }

  return {
    status: 404,
    errorBody: { error: { code: 'not_found', message: `unknown mock blob path ${url.pathname}` } },
  }
}
