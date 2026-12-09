import type {
  AgentPermission,
  OAuthAuthorizationRequest,
  OAuthAuthorizeContext,
  OAuthDecision,
} from '../api/types.ts'

export const OAUTH_SCOPE_ORDER: AgentPermission[] = [
  'read',
  'write',
  'upload',
  'publish',
  'comment',
  'study',
  'review',
  'admin',
]

export const DEFAULT_CONSENT_SCOPES: AgentPermission[] = ['read', 'write', 'upload']

/** External scope names are narrowed to the permissions the UI can explain. */
export function parseConsentScopes(scopes: readonly string[]): AgentPermission[] {
  return OAUTH_SCOPE_ORDER.filter((scope) => scopes.includes(scope))
}

export function consentScopes(
  context: Pick<OAuthAuthorizeContext, 'allowed_scopes' | 'default_scopes'>,
): AgentPermission[] {
  const allowed = new Set(parseConsentScopes(context.allowed_scopes))
  return DEFAULT_CONSENT_SCOPES.filter((scope) => allowed.has(scope))
}

export function toggleConsentScope(
  current: readonly AgentPermission[],
  scope: AgentPermission,
  allowed: readonly AgentPermission[],
): AgentPermission[] {
  if (!allowed.includes(scope)) {
    return OAUTH_SCOPE_ORDER.filter((item) => current.includes(item) && allowed.includes(item))
  }
  // Server: validate_permissions requires read and refuses publish without
  // write, so read stays on, publish brings write along, and clearing write
  // clears publish.
  const next = new Set(current)
  if (allowed.includes('read')) next.add('read')
  if (scope === 'read') {
    // read cannot be cleared
  } else if (next.has(scope)) {
    next.delete(scope)
    if (scope === 'write') next.delete('publish')
  } else if (scope === 'publish' && !allowed.includes('write')) {
    // publish without write would be refused
  } else {
    next.add(scope)
    if (scope === 'publish') next.add('write')
  }
  return OAUTH_SCOPE_ORDER.filter((item) => next.has(item) && allowed.includes(item))
}

export function buildOAuthAuthorizationRequest({
  context,
  decision,
  permissions,
  subjectGroupId,
}: {
  context: OAuthAuthorizeContext
  decision: OAuthDecision
  permissions: readonly AgentPermission[]
  subjectGroupId: string | null | undefined
}): OAuthAuthorizationRequest {
  return {
    decision,
    client_id: context.client.client_id,
    redirect_uri: context.client.redirect_uri,
    state: context.state ?? null,
    code_challenge: context.code_challenge,
    code_challenge_method: 'S256',
    resource: context.resource ?? null,
    permissions: OAUTH_SCOPE_ORDER.filter((scope) => permissions.includes(scope)),
    subject_group_id: subjectGroupId || null,
  }
}

/** Accept only a same-origin relative path; a browser treats `/\host` as absolute too. */
export function safeReturnTo(raw: string | null | undefined): string | null {
  if (!raw || !raw.startsWith('/') || raw.startsWith('//') || raw.startsWith('/\\')) return null
  for (const char of raw) {
    const code = char.charCodeAt(0)
    if (code < 0x20 || code === 0x7f) return null
  }
  return raw
}

export function isOAuthReturnTo(path: string): boolean {
  return path.startsWith('/oauth/')
}

export type LoginRedirect =
  | { kind: 'full_page'; path: string }
  | { kind: 'route'; path: string }

export function resolveLoginRedirect(raw: string | null | undefined): LoginRedirect {
  const path = safeReturnTo(raw)
  if (!path) return { kind: 'route', path: '/' }
  if (isOAuthReturnTo(path)) return { kind: 'full_page', path }
  return { kind: 'route', path }
}
