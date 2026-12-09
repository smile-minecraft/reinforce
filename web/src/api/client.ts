import type {
  AdjustPinsRequest,
  AgentTokenList,
  AgentTokenSummary,
  ChangePasswordRequest,
  CreatedInvite,
  PasswordResetLink,
  RedeemResetRequest,
  RedeemResetResponse,
  SetupRequest,
  CreateInviteRequest,
  CreateAgentTokenRequest,
  InviteList,
  RevokedResponse,
  ServerSettings,
  UpdateServerSettingsRequest,
  UpdateAgentTokenRequest,
  CreatedAgentToken,
  CreatedOAuthClient,
  CreateOAuthClientRequest,
  OAuthAuthorizationRequest,
  OAuthAuthorizeContext,
  OAuthClient,
  OAuthGrant,
  OAuthMeta,
  OAuthRedirectResponse,
  RevokeAgentTokenResponse,
  UpdateUserRequest,
  UserAccount,
  UserList,
  AdjustPinsResponse,
  Anchor,
  ApiMeta,
  AttemptDirection,
  AttemptLog,
  AuthSession,
  AuthStatus,
  CardQuestionsResponse,
  CardScheduling,
  CreateSessionRequest,
  CreateSessionResponse,
  CreateSubjectGroupRequest,
  Edge,
  ExamSet,
  ExamSetMeta,
  ExportRequest,
  ExportResult,
  FinishSessionResponse,
  GradedAnswer,
  GraphNode,
  KnowledgeCard,
  Note,
  ApproveProposalRequest,
  ListProposalsQuery,
  Proposal,
  QuestionCard,
  QuestionGroup,
  QuizAnswer,
  RawSessionState,
  RawTickOutcome,
  Resource,
  ReviseEntityKind,
  ReviseEntityRequest,
  ReviseEntityResponse,
  ReviseableEntity,
  ScoreResponse,
  SearchResult,
  SelectSessionQuestionResponse,
  SessionSnapshot,
  SessionState,
  SubjectGroup,
  SubmitAnswerResponse,
  TickOutcome,
  UpdateNoteViewSettingsRequest,
  UpdateOperationRequest,
  UpdateSubjectGroupRequest,
  CommentThreadView,
  CreateCommentReplyRequest,
  CreateCommentRequest,
  EntityVersion,
  RestoreVersionRequest,
  SetCommentResolvedRequest,
  UpdateCommentRequest,
  UploadTicket,
  UploadTicketRequest,
  ValidationErrorItem,
  ValidationReport,
  WeaknessReport,
  AnswerRecord,
  CreateEntityRequest,
  CreateLibraryFolderRequest,
  LibraryEntityKind,
  LibraryFolder,
  LibraryTreeResponse,
  UpdateEntityRequest,
  UpdateLibraryFolderRequest,
  SetupStatus,
} from './types'
import { parseSessionState, parseTickOutcome } from './types'
import { weaknessPath } from '../workspace/analyticsFilter'

export class ApiError extends Error {
  retryAfter?: number | null
  status: number
  code: string
  details?: unknown

  constructor(
    status: number,
    code: string,
    message: string,
    details?: unknown,
    retryAfter?: number | null,
  ) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.retryAfter = retryAfter ?? null
    Object.setPrototypeOf(this, ApiError.prototype)
    this.code = code
    this.details = details
  }
}

export function extractValidationReport(error: unknown): ValidationReport | null {
  if (!(error instanceof ApiError) || error.status !== 422) return null
  const details = error.details
  if (typeof details !== 'object' || details === null || !('errors' in details)) return null
  const rawErrors = (details as { errors?: unknown }).errors
  if (!Array.isArray(rawErrors)) return null
  const errors: ValidationErrorItem[] = rawErrors.filter(
    (item): item is ValidationErrorItem =>
      typeof item === 'object' &&
      item !== null &&
      typeof (item as ValidationErrorItem).field_path === 'string' &&
      typeof (item as ValidationErrorItem).message === 'string',
  )
  return errors.length > 0 ? { errors } : null
}

/**
 * True when the server reports that a record is gone. Callers offer the way back
 * instead of a retry, because repeating the same request can only fail again.
 */
export function isNotFoundError(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 404 || error.code === 'not_found')
}

// Localized error classification lives in ./errors (structural, no cycle back to this module).

let mockBlobUrlsCache: Record<string, string> | null = null

export function isMockMode(): boolean {
  if (!import.meta.env.DEV) return false
  if (typeof window === 'undefined') return false
  const params = new URLSearchParams(window.location.search)
  if (params.get('mock') === '1') {
    window.sessionStorage.setItem('reinforce:mock', '1')
    return true
  }
  if (params.get('mock') === '0') {
    window.sessionStorage.removeItem('reinforce:mock')
    return false
  }
  return window.sessionStorage.getItem('reinforce:mock') === '1'
}

if (import.meta.env.DEV && isMockMode()) {
  void import('./mock/data').then((mod) => {
    mockBlobUrlsCache = mod.MOCK_BLOB_URLS
  })
}

export function resourceBlobUrl(resourceId: string): string {
  if (import.meta.env.DEV && isMockMode() && mockBlobUrlsCache?.[resourceId]) {
    return mockBlobUrlsCache[resourceId]
  }
  return `/api/resources/${encodeURIComponent(resourceId)}/blob`
}

function delay(milliseconds: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, milliseconds))
}

/**
 * Sends the file to a minted one-time upload URL.
 *
 * `fetch` cannot report upload progress, so the request goes through XHR: the
 * surface shows the same byte-level progress a slow phone connection produces.
 * The mock build walks the same states so the flow is testable offline.
 */
async function uploadFileToTicket({
  uploadUrl,
  file,
  onProgress,
  signal,
}: {
  uploadUrl: string
  file: File
  onProgress?: (fraction: number) => void
  signal?: AbortSignal
}): Promise<Resource> {
  if (signal?.aborted) throw new UploadCancelledError()

  if (import.meta.env.DEV && isMockMode()) {
    const { handleMockRequest } = await import('./mock/handler')
    // Bigger files take longer, so the bar and the cancel button behave like a
    // real upload instead of flashing past.
    const steps = 5
    const stepDelay = Math.min(150, 40 + Math.round(file.size / 100_000))
    for (let step = 1; step <= steps; step += 1) {
      await delay(stepDelay)
      if (signal?.aborted) throw new UploadCancelledError()
      onProgress?.(step / steps)
    }
    if (signal?.aborted) throw new UploadCancelledError()
    const mockRes = await handleMockRequest(uploadUrl, { method: 'PUT', body: file })
    if (mockRes.status >= 400) {
      const envelope = mockRes.body as ErrorEnvelope
      throw new ApiError(
        mockRes.status,
        envelope?.error?.code ?? 'mock_error',
        envelope?.error?.message ?? 'Mock upload failed',
        envelope?.error?.details,
      )
    }
    return mockRes.body as Resource
  }

  return new Promise<Resource>((resolve, reject) => {
    const request = new XMLHttpRequest()
    request.open('PUT', uploadUrl)
    request.setRequestHeader('Content-Type', file.type)
    request.upload.onprogress = (event) => {
      if (event.lengthComputable && event.total > 0) onProgress?.(event.loaded / event.total)
    }
    request.onabort = () => reject(new UploadCancelledError())
    request.onerror = () =>
      reject(new ApiError(0, 'network_error', 'the upload could not reach the server'))
    request.ontimeout = () =>
      reject(new ApiError(0, 'network_error', 'the upload timed out'))
    request.onload = () => {
      if (request.status >= 200 && request.status < 300) {
        try {
          resolve(JSON.parse(request.responseText) as Resource)
        } catch {
          reject(new ApiError(request.status, 'invalid_response', 'the upload response was not JSON'))
        }
        return
      }
      reject(apiErrorFromBody(request.status, request.responseText))
    }
    signal?.addEventListener('abort', () => request.abort(), { once: true })
    request.send(file)
  })
}

interface ErrorEnvelope {
  error?: {
    code?: string
    message?: string
    details?: unknown
  }
}

function parseRetryAfter(response: Response): number | null {
  const raw = response.headers.get('Retry-After')
  if (!raw) return null
  const secs = Number(raw)
  return Number.isFinite(secs) ? Math.max(0, Math.ceil(secs)) : null
}

async function parseErrorResponse(response: Response): Promise<ApiError> {
  let code = `http_${response.status}`
  let message = response.statusText || 'Request failed'
  let details: unknown
  try {
    const parsed = (await response.json()) as ErrorEnvelope
    if (parsed?.error) {
      code = parsed.error.code ?? code
      message = parsed.error.message ?? message
      details = parsed.error.details
    }
  } catch {
    // Fall back to HTTP status text when response is not JSON.
  }
  return new ApiError(response.status, code, message, details, parseRetryAfter(response))
}

/** Thrown when the caller cancels an upload, so the surface can stay quiet. */
export class UploadCancelledError extends Error {
  constructor() {
    super('upload cancelled')
    this.name = 'UploadCancelledError'
  }
}

export function isUploadCancelled(error: unknown): boolean {
  return (
    error instanceof UploadCancelledError ||
    (error instanceof DOMException && error.name === 'AbortError')
  )
}

function apiErrorFromBody(status: number, text: string): ApiError {
  let code = `http_${status}`
  let message = 'Request failed'
  let details: unknown
  try {
    const parsed = JSON.parse(text) as ErrorEnvelope
    if (parsed?.error) {
      code = parsed.error.code ?? code
      message = parsed.error.message ?? message
      details = parsed.error.details
    }
  } catch {
    // Fall back to the HTTP status when the body is not JSON.
  }
  return new ApiError(status, code, message, details)
}

async function apiFetch<T>(path: string, init?: RequestInit): Promise<T> {
  if (import.meta.env.DEV && isMockMode()) {
    const [{ handleMockRequest }, { MOCK_BLOB_URLS }] = await Promise.all([
      import('./mock/handler'),
      import('./mock/data'),
    ])
    mockBlobUrlsCache = MOCK_BLOB_URLS
    const mockRes = await handleMockRequest(path, init)
    if (mockRes.status >= 400) {
      const env = mockRes.body as ErrorEnvelope
      throw new ApiError(
        mockRes.status,
        env?.error?.code ?? 'mock_error',
        env?.error?.message ?? 'Mock request failed',
        env?.error?.details,
      )
    }
    return mockRes.body as T
  }

  const headers = new Headers(init?.headers)
  if (init?.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json')
  }

  const response = await fetch(path, {
    ...init,
    headers,
    credentials: 'same-origin',
  })

  if (!response.ok) {
    throw await parseErrorResponse(response)
  }

  if (response.status === 204) {
    return undefined as T
  }
  return (await response.json()) as T
}

function parseFilenameFromHeader(headerValue: string | null, fallback: string): string {
  if (!headerValue) return fallback
  const utf8Match = headerValue.match(/filename\*=UTF-8''([^;\s]+)/i)
  if (utf8Match?.[1]) {
    try {
      return decodeURIComponent(utf8Match[1])
    } catch {
      return utf8Match[1]
    }
  }
  const plainMatch = headerValue.match(/filename="?([^";\n]+)"?/i)
  return plainMatch?.[1]?.trim() || fallback
}

async function apiFetchBlob(
  path: string,
  init: RequestInit | undefined,
  fallbackFilename: string,
): Promise<ExportResult> {
  if (import.meta.env.DEV && isMockMode()) {
    const [{ handleMockBlobRequest }, { MOCK_BLOB_URLS }] = await Promise.all([
      import('./mock/handler'),
      import('./mock/data'),
    ])
    mockBlobUrlsCache = MOCK_BLOB_URLS
    const mockRes = await handleMockBlobRequest(path, init)
    if (mockRes.status >= 400) {
      const env = mockRes.errorBody as ErrorEnvelope
      throw new ApiError(
        mockRes.status,
        env?.error?.code ?? 'mock_error',
        env?.error?.message ?? 'Mock export failed',
        env?.error?.details,
      )
    }
    return {
      blob: mockRes.blob!,
      filename: mockRes.filename ?? fallbackFilename,
      contentType: mockRes.contentType ?? mockRes.blob!.type,
    }
  }

  const headers = new Headers(init?.headers)
  if (init?.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json')
  }

  const response = await fetch(path, {
    ...init,
    headers,
    credentials: 'same-origin',
  })

  if (!response.ok) {
    throw await parseErrorResponse(response)
  }

  const blob = await response.blob()
  const contentType = response.headers.get('Content-Type') ?? blob.type
  const filename = parseFilenameFromHeader(
    response.headers.get('Content-Disposition'),
    fallbackFilename,
  )
  return { blob, filename, contentType }
}

function buildQuery(params: Record<string, string | number | undefined>): string {
  const qs = new URLSearchParams()
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== '') qs.set(k, String(v))
  }
  const str = qs.toString()
  return str ? `?${str}` : ''
}

export const api = {
  // Meta & Auth
  getMeta: () => apiFetch<ApiMeta>('/api/meta'),
  getAuthStatus: () => apiFetch<AuthStatus>('/api/auth/status'),
  getAuthSession: () => apiFetch<AuthSession>('/api/auth/session'),
  getSetupStatus: () => apiFetch<SetupStatus>('/api/auth/setup'),
  setupAdmin: (body: SetupRequest) =>
    apiFetch<AuthSession>('/api/auth/setup', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  login: (body: { username: string; password: string }) =>
    apiFetch<AuthSession>('/api/auth/login', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  register: (body: { invite_code: string; username: string; password: string }) =>
    apiFetch<{ user_id: string }>('/api/auth/register', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  createPasswordResetLink: (id: string) =>
    apiFetch<PasswordResetLink>(`/api/admin/users/${encodeURIComponent(id)}/password-reset`, {
      method: 'POST',
    }),
  redeemPasswordReset: (body: RedeemResetRequest) =>
    apiFetch<RedeemResetResponse>('/api/auth/reset-password', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  logout: () => apiFetch<{ ok: boolean }>('/api/auth/logout', { method: 'POST' }),
  changePassword: (body: ChangePasswordRequest) =>
    apiFetch<{ ok: boolean }>('/api/auth/password', {
      method: 'POST',
      body: JSON.stringify(body),
    }),

  // Invites and account administration (owner only)
  listInvites: () => apiFetch<InviteList>('/api/auth/invites'),
  createInvite: (body: CreateInviteRequest) =>
    apiFetch<CreatedInvite>('/api/auth/invites', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  revokeInvite: (id: string) =>
    apiFetch<RevokedResponse>(`/api/auth/invites/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  listUsers: () => apiFetch<UserList>('/api/auth/users'),
  getUser: (id: string) => apiFetch<UserAccount>(`/api/auth/users/${encodeURIComponent(id)}`),
  updateUser: (id: string, body: UpdateUserRequest) =>
    apiFetch<UserAccount>(`/api/auth/users/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  revokeUserSessions: (id: string) =>
    apiFetch<RevokedResponse>(`/api/auth/users/${encodeURIComponent(id)}/sessions`, {
      method: 'DELETE',
    }),

  // MCP agent tokens
  listAgentTokens: () => apiFetch<AgentTokenList>('/api/auth/agent-tokens'),
  getServerSettings: () => apiFetch<ServerSettings>('/api/settings'),
  updateServerSettings: (body: UpdateServerSettingsRequest) =>
    apiFetch<ServerSettings>('/api/settings', { method: 'PUT', body: JSON.stringify(body) }),
  updateAgentToken: ({ id, body }: { id: string; body: UpdateAgentTokenRequest }) =>
    apiFetch<AgentTokenSummary>(`/api/auth/agent-tokens/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  createAgentToken: (body: CreateAgentTokenRequest) =>
    apiFetch<CreatedAgentToken>('/api/auth/agent-tokens', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  revokeAgentToken: (id: string) =>
    apiFetch<RevokeAgentTokenResponse>(`/api/auth/agent-tokens/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),

  // MCP OAuth 2.1
  getOAuthAuthorizeContext: (search: string) =>
    apiFetch<OAuthAuthorizeContext>(
      `/api/oauth/authorize/context${search.startsWith('?') || !search ? search : `?${search}`}`,
    ),
  submitOAuthAuthorization: (body: OAuthAuthorizationRequest) =>
    apiFetch<OAuthRedirectResponse>('/oauth/authorize', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  getOAuthMeta: () => apiFetch<OAuthMeta>('/api/oauth/meta'),
  listOAuthGrants: () =>
    apiFetch<{ grants: OAuthGrant[] }>('/api/oauth/grants').then((res) => res.grants),
  revokeOAuthGrant: (id: string) =>
    apiFetch<{ ok: boolean }>(`/api/oauth/grants/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  listOAuthClients: () =>
    apiFetch<{ clients: OAuthClient[] }>('/api/oauth/clients').then((res) => res.clients),
  createOAuthClient: (body: CreateOAuthClientRequest) =>
    apiFetch<CreatedOAuthClient>('/api/oauth/clients', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  deleteOAuthClient: (clientId: string) =>
    apiFetch<{ ok: boolean }>(`/api/oauth/clients/${encodeURIComponent(clientId)}`, {
      method: 'DELETE',
    }),

  // Content
  listNotes: (params?: { subject?: string; status?: string; limit?: number }) =>
    apiFetch<Note[]>(`/api/notes${buildQuery(params ?? {})}`),
  getNote: (id: string) => apiFetch<Note>(`/api/notes/${encodeURIComponent(id)}`),
  listNoteEdges: (id: string) => apiFetch<Edge[]>(`/api/notes/${encodeURIComponent(id)}/edges`),
  updateNoteViewSettings: (id: string, body: UpdateNoteViewSettingsRequest) =>
    apiFetch<Note>(`/api/notes/${encodeURIComponent(id)}/view_settings`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),

  listKnowledgeCards: (params?: { subject?: string; status?: string; limit?: number }) =>
    apiFetch<KnowledgeCard[]>(`/api/knowledge_cards${buildQuery(params ?? {})}`),
  getKnowledgeCard: (id: string) =>
    apiFetch<KnowledgeCard>(`/api/knowledge_cards/${encodeURIComponent(id)}`),
  listCardQuestions: (id: string) =>
    apiFetch<CardQuestionsResponse>(`/api/knowledge_cards/${encodeURIComponent(id)}/questions`),

  // Subject Groups (Nested)
  listSubjectGroups: () => apiFetch<SubjectGroup[]>('/api/subject_groups'),
  createSubjectGroup: (body: CreateSubjectGroupRequest) =>
    apiFetch<SubjectGroup>('/api/subject_groups', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  updateSubjectGroup: (id: string, body: UpdateSubjectGroupRequest) =>
    apiFetch<SubjectGroup>(`/api/subject_groups/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  deleteSubjectGroup: (id: string) =>
    apiFetch<{ ok: boolean }>(`/api/subject_groups/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),

  listQuestionGroups: (examSetId?: string) =>
    apiFetch<QuestionGroup[]>(`/api/question_groups${buildQuery({ exam_set_id: examSetId })}`),
  getQuestionGroup: (id: string) =>
    apiFetch<QuestionGroup>(`/api/question_groups/${encodeURIComponent(id)}`),

  listQuestions: (params?: { subject?: string; status?: string; limit?: number }) =>
    apiFetch<QuestionCard[]>(`/api/questions${buildQuery(params ?? {})}`),
  getQuestion: (id: string) => apiFetch<QuestionCard>(`/api/questions/${encodeURIComponent(id)}`),

  listExamSets: (params?: { subject?: string; limit?: number }) =>
    apiFetch<ExamSet[]>(`/api/exam_sets${buildQuery(params ?? {})}`),
  getExamSet: (id: string) => apiFetch<ExamSet>(`/api/exam_sets/${encodeURIComponent(id)}`),

  search: (q: string, limit?: number) =>
    apiFetch<SearchResult[]>(`/api/search${buildQuery({ q, limit })}`),

  graphNeighbors: (kind: 'card' | 'question' | 'option', id: string, depth = 1) =>
    apiFetch<GraphNode[]>(
      `/api/graph/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/neighbors${buildQuery({ depth })}`,
    ),

  getResource: (id: string) => apiFetch<Resource>(`/api/resources/${encodeURIComponent(id)}`),
  getAnchor: (id: string) => apiFetch<Anchor>(`/api/anchors/${encodeURIComponent(id)}`),
  createUploadTicket: (body: UploadTicketRequest) =>
    apiFetch<UploadTicket>('/api/resources/upload-tickets', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  uploadFileToTicket: (input: {
    uploadUrl: string
    file: File
    onProgress?: (fraction: number) => void
    signal?: AbortSignal
  }) => uploadFileToTicket(input),

  // Personal library and direct writes (permissions v2)
  getLibraryTree: () => apiFetch<LibraryTreeResponse>('/api/library/tree'),
  createLibraryFolder: (body: CreateLibraryFolderRequest) =>
    apiFetch<LibraryFolder>('/api/library/folders', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  updateLibraryFolder: (id: string, body: UpdateLibraryFolderRequest) =>
    apiFetch<LibraryFolder>(`/api/library/folders/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  deleteLibraryFolder: (id: string) =>
    apiFetch<{ ok: boolean }>(`/api/library/folders/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  createEntity: <T = ReviseableEntity>(body: CreateEntityRequest) =>
    apiFetch<T>('/api/entities', { method: 'POST', body: JSON.stringify(body) }),
  updateEntity: <T = ReviseableEntity>(
    kind: LibraryEntityKind,
    id: string,
    body: UpdateEntityRequest,
  ) =>
    apiFetch<T>(`/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  deleteEntity: (kind: LibraryEntityKind, id: string) =>
    apiFetch<{ ok: boolean }>(
      `/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}`,
      { method: 'DELETE' },
    ),

  // Block-anchored comments and version history (public reading pages)
  listComments: (kind: ReviseEntityKind, id: string) =>
    apiFetch<CommentThreadView[]>(
      `/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/comments`,
    ),
  createComment: (kind: ReviseEntityKind, id: string, body: CreateCommentRequest) =>
    apiFetch<CommentThreadView>(
      `/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/comments`,
      { method: 'POST', body: JSON.stringify(body) },
    ),
  replyComment: (threadId: string, body: CreateCommentReplyRequest) =>
    apiFetch<CommentThreadView>(`/api/comment-threads/${encodeURIComponent(threadId)}/messages`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  setCommentResolved: (threadId: string, body: SetCommentResolvedRequest) =>
    apiFetch<CommentThreadView>(`/api/comment-threads/${encodeURIComponent(threadId)}/resolve`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  updateComment: (messageId: string, body: UpdateCommentRequest) =>
    apiFetch<CommentThreadView>(`/api/comment-messages/${encodeURIComponent(messageId)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  deleteComment: (messageId: string) =>
    apiFetch<CommentThreadView | { ok: boolean }>(`/api/comment-messages/${encodeURIComponent(messageId)}`, {
      method: 'DELETE',
    }),
  listVersions: (kind: ReviseEntityKind, id: string) =>
    apiFetch<EntityVersion[]>(`/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/versions`),
  restoreVersion: (kind: ReviseEntityKind, id: string, version: number, body: RestoreVersionRequest = {}) =>
    apiFetch<ReviseableEntity>(
      `/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/versions/${version}/restore`,
      { method: 'POST', body: JSON.stringify(body) },
    ),

  // Proposals & Triage
  listProposals: ({ status, mine }: ListProposalsQuery = {}) =>
    apiFetch<Proposal[]>(
      `/api/proposals${buildQuery({ status, mine: mine === undefined ? undefined : String(mine) })}`,
    ),
  /** Sends a private record, with the private cards and resources it uses, for review. */
  publishEntity: (kind: ReviseEntityKind, id: string) =>
    apiFetch<Proposal>(
      `/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/publish`,
      { method: 'POST' },
    ),
  withdrawProposal: (id: string) =>
    apiFetch<Proposal>(`/api/proposals/${encodeURIComponent(id)}/withdraw`, { method: 'POST' }),
  reviseEntity: (kind: ReviseEntityKind, id: string, body: ReviseEntityRequest) =>
    apiFetch<ReviseEntityResponse>(
      `/api/entities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/revise`,
      {
        method: 'POST',
        body: JSON.stringify(body),
      },
    ),
  getProposal: (id: string) => apiFetch<Proposal>(`/api/proposals/${encodeURIComponent(id)}`),
  approveProposal: (id: string, body: ApproveProposalRequest) =>
    apiFetch<Proposal>(`/api/proposals/${encodeURIComponent(id)}/approve`, {
      method: 'POST',
      // `promote_verified` keeps servers from before the contract working.
      body: JSON.stringify({ ...body, promote_verified: body.verify }),
    }),
  rejectProposal: (id: string, body: { review_note: string }) =>
    apiFetch<Proposal>(`/api/proposals/${encodeURIComponent(id)}/reject`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  adjustProposalPins: (id: string, body: AdjustPinsRequest) =>
    apiFetch<AdjustPinsResponse>(`/api/proposals/${encodeURIComponent(id)}/pins`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  updateProposalOperation: (id: string, index: number, body: UpdateOperationRequest) =>
    apiFetch<Proposal>(
      `/api/proposals/${encodeURIComponent(id)}/operations/${encodeURIComponent(String(index))}`,
      {
        method: 'PATCH',
        body: JSON.stringify(body),
      },
    ),

  // Export
  exportContent: (body: ExportRequest) => {
    const ext = body.format === 'pdf' ? 'pdf' : 'zip'
    const scopeTag =
      body.scope.kind === 'note'
        ? 'note'
        : body.scope.kind === 'subject'
          ? body.scope.subject
          : 'weakness'
    const fallback = `reinforce-${scopeTag}-${body.preset ?? body.format}.${ext}`
    return apiFetchBlob(
      '/api/export',
      {
        method: 'POST',
        body: JSON.stringify(body),
      },
      fallback,
    )
  },

  // Study
  createSession: async (request: CreateSessionRequest): Promise<CreateSessionResponse> => {
    const raw = await apiFetch<{
      session_id: string
      state: RawSessionState
      question_count: number
    }>('/api/study/sessions', {
      method: 'POST',
      body: JSON.stringify(request),
    })
    return {
      session_id: raw.session_id,
      state: parseSessionState(raw.state),
      question_count: raw.question_count,
    }
  },

  getSession: async (id: string): Promise<SessionSnapshot> => {
    const raw = await apiFetch<{
      session_id: string
      mode: SessionSnapshot['mode']
      state: RawSessionState
      question: QuestionCard | null
      question_count: number
      questions?: QuestionCard[]
      question_groups?: Record<string, QuestionGroup>
      exam_sets?: Record<string, ExamSetMeta>
      answers?: AnswerRecord[]
      graded?: GradedAnswer[]
    }>(`/api/study/sessions/${encodeURIComponent(id)}`)
    return {
      session_id: raw.session_id,
      mode: raw.mode,
      state: parseSessionState(raw.state),
      question: raw.question,
      question_count: raw.question_count,
      questions: raw.questions,
      question_groups: raw.question_groups,
      exam_sets: raw.exam_sets,
      answers: raw.answers,
      graded: raw.graded,
    }
  },

  selectSessionQuestion: async (
    id: string,
    index: number,
  ): Promise<SelectSessionQuestionResponse> => {
    const raw = await apiFetch<{
      state: RawSessionState
      question: QuestionCard | null
    }>(`/api/study/sessions/${encodeURIComponent(id)}/select`, {
      method: 'POST',
      body: JSON.stringify({ index }),
    })
    return {
      state: parseSessionState(raw.state),
      question: raw.question,
    }
  },

  startSession: async (id: string): Promise<{ state: SessionState }> => {
    const raw = await apiFetch<{ state: RawSessionState }>(
      `/api/study/sessions/${encodeURIComponent(id)}/start`,
      { method: 'POST' },
    )
    return { state: parseSessionState(raw.state) }
  },

  pauseSession: async (id: string): Promise<{ state: SessionState }> => {
    const raw = await apiFetch<{ state: RawSessionState }>(
      `/api/study/sessions/${encodeURIComponent(id)}/pause`,
      { method: 'POST' },
    )
    return { state: parseSessionState(raw.state) }
  },

  resumeSession: async (id: string): Promise<{ state: SessionState }> => {
    const raw = await apiFetch<{ state: RawSessionState }>(
      `/api/study/sessions/${encodeURIComponent(id)}/resume`,
      { method: 'POST' },
    )
    return { state: parseSessionState(raw.state) }
  },

  tickSession: async (id: string): Promise<TickOutcome> => {
    const raw = await apiFetch<RawTickOutcome>(
      `/api/study/sessions/${encodeURIComponent(id)}/tick`,
      { method: 'POST' },
    )
    return parseTickOutcome(raw)
  },

  submitAnswer: async (id: string, answer: QuizAnswer): Promise<SubmitAnswerResponse> => {
    const raw = await apiFetch<{
      state: RawSessionState
      index?: number
      grading: SubmitAnswerResponse['grading']
      revealed_question?: QuestionCard | null
    }>(`/api/study/sessions/${encodeURIComponent(id)}/answers`, {
      method: 'POST',
      body: JSON.stringify(answer),
    })
    return {
      state: parseSessionState(raw.state),
      index: raw.index,
      grading: raw.grading,
      revealed_question: raw.revealed_question,
    }
  },

  finishSession: (id: string) =>
    apiFetch<FinishSessionResponse>(`/api/study/sessions/${encodeURIComponent(id)}/finish`, {
      method: 'POST',
    }),

  getSessionScore: (id: string) =>
    apiFetch<ScoreResponse>(`/api/study/sessions/${encodeURIComponent(id)}/score`),

  listAttempts: (params?: { card_id?: string; direction?: AttemptDirection }) =>
    apiFetch<AttemptLog[]>(`/api/study/attempts${buildQuery(params ?? {})}`),

  getScheduling: (cardId: string, direction?: AttemptDirection) =>
    apiFetch<CardScheduling | null>(
      `/api/study/scheduling${buildQuery({ card_id: cardId, direction })}`,
    ),

  getWeaknessReport: (limit = 20, subjects?: string[]) =>
    apiFetch<WeaknessReport>(weaknessPath(limit, subjects)),
}
