import i18n from 'i18next'

/**
 * Localized presentation for API and network failures.
 *
 * Backend messages stay available for debugging through `technicalDetail`,
 * but primary UI copy is always derived from the status/code classification
 * below. This keeps raw English server text out of the main error message.
 */
export type ApiErrorCategory =
  | 'unauthorized'
  | 'forbidden'
  | 'invalidCredentials'
  | 'notFound'
  | 'conflict'
  | 'validation'
  | 'network'
  | 'rateLimited'
  | 'generic'

export type ApiErrorTranslator = (key: string, options?: Record<string, unknown>) => string

/** Adapts a react-i18next t function (many overloads) to ApiErrorTranslator. */
export function asApiErrorTranslator(tFn: (...args: never[]) => unknown): ApiErrorTranslator {
  const fn = tFn as unknown as (key: string, options?: Record<string, unknown>) => string
  return (key, options) => (options ? fn(key, options) : fn(key))
}

const AUTH_CODES = new Set([
  'unauthorized',
  'unauthenticated',
  'authentication_required',
  'invalid_token',
  'token_expired',
  'session_expired',
])

const CREDENTIAL_CODES = new Set([
  'invalid_credentials',
  'invalid_username_or_password',
  'bad_credentials',
])

const FORBIDDEN_CODES = new Set([
  'forbidden',
  'permission_denied',
  'no_permission',
  'not_authorized',
])

const RATE_LIMIT_CODES = new Set(['too_many_requests', 'rate_limited', 'rate_limit_exceeded'])

const SPECIFIC_CODES: Record<string, string> = {
  setup_unavailable: 'auth.errors.setupUnavailable',
  invalid_setup_token: 'auth.errors.invalidSetupToken',
  invalid_password_reset_token: 'auth.errors.invalidResetToken',
  ungrantable_agent_permission: 'agents.errors.ungrantable',
  last_admin_required: 'access.errors.lastAdmin',
  cannot_disable_self: 'access.errors.cannotDisableSelf',
}

const CONFLICT_CODES = new Set([
  'conflict',
  'version_conflict',
  'outdated',
  'stale_version',
  'duplicate',
  'unique_violation',
])

const VALIDATION_CODES = new Set([
  'validation_error',
  'validation_failed',
  'invalid_request',
  'bad_request',
  'unprocessable_entity',
])

const NETWORK_CODES = new Set(['network_error', 'network', 'timeout', 'timed_out'])

/** Structural view of ApiError from ./client (avoids a client/errors cycle). */
interface ApiErrorLike {
  status: number
  code: string
  message?: string
  details?: Record<string, unknown> | null
  retryAfter?: number | null
  cause?: unknown
}

function apiErrorOf(error: unknown): ApiErrorLike | null {
  if (typeof error !== 'object' || error === null) return null
  const candidate = error as Partial<ApiErrorLike>
  if (typeof candidate.status === 'number' && typeof candidate.code === 'string') {
    if (error instanceof Error || candidate.message !== undefined) {
      return candidate as ApiErrorLike
    }
  }
  return null
}

/** Classifies a failure without exposing the backend message in the UI. */
export function classifyApiError(error: unknown): ApiErrorCategory {
  const apiError = apiErrorOf(error)
  if (!apiError) {
    if (error instanceof TypeError) return 'network'
    return 'generic'
  }

  const code = apiError.code.toLowerCase()
  const { status } = apiError

  if (status === 0 || NETWORK_CODES.has(code)) return 'network'
  if (CREDENTIAL_CODES.has(code)) return 'invalidCredentials'
  if (status === 401 || AUTH_CODES.has(code)) return 'unauthorized'
  if (status === 403 || FORBIDDEN_CODES.has(code)) return 'forbidden'
  if (status === 404 || code === 'not_found') return 'notFound'
  if (status === 409 || CONFLICT_CODES.has(code)) return 'conflict'
  if (status === 422 || VALIDATION_CODES.has(code)) return 'validation'
  if (status === 429 || RATE_LIMIT_CODES.has(code)) return 'rateLimited'
  return 'generic'
}

/** True when the record is gone; callers must not offer retry for these. */
export function isNotFoundApiError(error: unknown): boolean {
  return classifyApiError(error) === 'notFound'
}

/** True for transient/load failures where a retry button is useful. */
export function isRetryableApiError(error: unknown): boolean {
  const category = classifyApiError(error)
  return category === 'network' || category === 'generic' || category === 'unauthorized'
}

const CATEGORY_KEYS: Record<ApiErrorCategory, string> = {
  unauthorized: 'common.errors.unauthorized',
  forbidden: 'common.errors.forbidden',
  invalidCredentials: 'common.errors.invalidCredentials',
  notFound: 'common.errors.notFound',
  conflict: 'common.errors.conflict',
  validation: 'common.errors.validation',
  network: 'common.errors.network',
  rateLimited: 'common.errors.rateLimited',
  generic: 'common.errorGeneric',
}

function defaultTranslate(key: string, options?: Record<string, unknown>): string {
  return options ? (i18n.t(key, options) as string) : (i18n.t(key) as string)
}

/** Returns the i18n key for an error so callers can translate with their own `t`. */
export function localizedErrorKey(error: unknown): string {
  return CATEGORY_KEYS[classifyApiError(error)]
}

/**
 * Returns localized primary copy for an error. Pass a react-i18next `t`
 * function from a component, or rely on the shared i18n instance outside React.
 */
export function localizedErrorMessage(
  error: unknown,
  translate: ApiErrorTranslator = defaultTranslate,
): string {
  return translate(CATEGORY_KEYS[classifyApiError(error)])
}

/** Short label used for expandable technical details. */
export function localizedErrorDetailLabel(
  translate: ApiErrorTranslator = defaultTranslate,
): string {
  return translate('common.errors.technicalDetails')
}

/**
 * Raw backend detail for a <details> section or console only. Never use this
 * as the primary visible error text.
 */
export function technicalErrorDetail(error: unknown): string | null {
  if (error instanceof Error && error.message.trim()) return error.message
  if (typeof error === 'string' && error.trim()) return error
  const apiError = apiErrorOf(error)
  if (apiError?.message?.trim()) return apiError.message
  return null
}

/** i18n key for a specific server code, or null when it maps to a category. */
export function localizedErrorKeyForCode(code: string): string | null {
  return SPECIFIC_CODES[code.toLowerCase()] ?? null
}

/**
 * Seconds to wait before retrying a 429. Prefers Retry-After header value
 * surfaced on the ApiError, then server details.retry_after_secs.
 */
export function retryAfterSeconds(error: unknown): number | null {
  const apiError = apiErrorOf(error)
  if (!apiError) return null
  if (typeof apiError.retryAfter === 'number' && Number.isFinite(apiError.retryAfter)) {
    return Math.max(0, Math.ceil(apiError.retryAfter))
  }
  const details = apiError.details
  if (details && typeof details === 'object') {
    const raw = (details as Record<string, unknown>).retry_after_secs
    if (typeof raw === 'number' && Number.isFinite(raw)) return Math.max(0, Math.ceil(raw))
    if (typeof raw === 'string') {
      const parsed = Number(raw)
      if (Number.isFinite(parsed)) return Math.max(0, Math.ceil(parsed))
    }
  }
  return null
}

/** True for 429 rate-limit failures. */
export function isRateLimitedError(error: unknown): boolean {
  return classifyApiError(error) === 'rateLimited'
}

/** Localized message honouring specific codes and 429 wait seconds. */
export function localizedErrorMessageFor(error: unknown, translate: ApiErrorTranslator = defaultTranslate, opts?: { seconds?: number }): string {
  const apiError = apiErrorOf(error)
  const specific = apiError ? SPECIFIC_CODES[apiError.code.toLowerCase()] : null
  if (specific) return translate(specific)
  const key = CATEGORY_KEYS[classifyApiError(error)]
  const seconds = opts?.seconds ?? retryAfterSeconds(error)
  if (key === 'common.errors.rateLimited' && seconds !== null && seconds !== undefined) {
    return translate(key, { seconds })
  }
  return translate(key)
}

/** True when the record is gone; callers must not offer retry for these. */
export function isNotFoundApiError(error: unknown): boolean {
  return classifyApiError(error) === 'notFound'
}

/** True for transient/load failures where a retry button is useful. */
export function isRetryableApiError(error: unknown): boolean {
  const category = classifyApiError(error)
  return category === 'network' || category === 'generic' || category === 'unauthorized'
}

const CATEGORY_KEYS: Record<ApiErrorCategory, string> = {
  unauthorized: 'common.errors.unauthorized',
  forbidden: 'common.errors.forbidden',
  invalidCredentials: 'common.errors.invalidCredentials',
  notFound: 'common.errors.notFound',
  conflict: 'common.errors.conflict',
  validation: 'common.errors.validation',
  network: 'common.errors.network',
  generic: 'common.errorGeneric',
}

function defaultTranslate(key: string, options?: Record<string, unknown>): string {
  return options ? (i18n.t(key, options) as string) : (i18n.t(key) as string)
}

/** Returns the i18n key for an error so callers can translate with their own `t`. */
export function localizedErrorKey(error: unknown): string {
  return CATEGORY_KEYS[classifyApiError(error)]
}

/**
 * Returns localized primary copy for an error. Pass a react-i18next `t`
 * function from a component, or rely on the shared i18n instance outside React.
 */
export function localizedErrorMessage(
  error: unknown,
  translate: ApiErrorTranslator = defaultTranslate,
): string {
  return translate(CATEGORY_KEYS[classifyApiError(error)])
}

/** Short label used for expandable technical details. */
export function localizedErrorDetailLabel(
  translate: ApiErrorTranslator = defaultTranslate,
): string {
  return translate('common.errors.technicalDetails')
}

/**
 * Raw backend detail for a <details> section or console only. Never use this
 * as the primary visible error text.
 */
export function technicalErrorDetail(error: unknown): string | null {
  if (error instanceof Error && error.message.trim()) return error.message
  if (typeof error === 'string' && error.trim()) return error
  const apiError = apiErrorOf(error)
  if (apiError?.message?.trim()) return apiError.message
  return null
}
