import type { AuthStatus, CapabilityId, UserRole } from '../api/types.ts'

/** Pure helpers for auth gating, kept free of React for unit tests. */
export const ACCOUNT_ROLES: UserRole[] = ['user', 'contributor', 'admin']

export function isAccountRole(value: string | undefined | null): value is UserRole {
  return value === 'user' || value === 'contributor' || value === 'admin'
}

export function hasCapability(caps: readonly CapabilityId[] | null | undefined, cap: CapabilityId): boolean {
  return Boolean(caps?.includes(cap))
}

export interface ManageAccess {
  review: boolean
  agents: boolean
  access: boolean
  subjects: boolean
  /** Site settings (name + review policy): admin cap only. */
  site: boolean
  /** The version next to the site name: admin cap only. */
  showVersion: boolean
}

/**
 * Which management entries the navigation shows.
 * Driven only by session caps from GET /api/auth/session.
 * Single mode (no invite) keeps the legacy open behaviour.
 */
export function deriveManageAccess(
  status: AuthStatus | undefined,
  caps: readonly CapabilityId[] | null | undefined,
): ManageAccess {
  if (!status)
    return { review: false, agents: false, access: false, subjects: false, site: false, showVersion: false }
  if (status.auth_mode !== 'invite')
    return { review: true, agents: true, access: false, subjects: true, site: true, showVersion: true }
  if (!status.authenticated)
    return { review: false, agents: false, access: false, subjects: false, site: false, showVersion: false }
  return {
    // Server: can_review_any_proposal is the review capability.
    // (submit/upload need contributor standing; see can_submit_any_proposal
    // and can_upload in crates/reinforce-core/src/db/access.rs, and the
    // session's can_submit_proposals flag.)
    review: hasCapability(caps, 'review'),
    // Every interactive session may manage its own connection keys (the
    // server's can_manage_own_agent_tokens); grants are capped by role.
    agents: true,
    // Server: can_manage_system, i.e. the admin capability.
    access: hasCapability(caps, 'admin'),
    // Server: can_edit_subject_group needs an interactive contributor-or-up
    // session; edit_public_any is held by exactly those roles.
    subjects: hasCapability(caps, 'edit_public_any'),
    site: hasCapability(caps, 'admin'),
    showVersion: hasCapability(caps, 'admin'),
  }
}

export interface RouteDecision {
  kind: 'allow' | 'redirect-login' | 'redirect-setup' | 'loading'
  to?: string
}

/** Where an unauthenticated visitor should land. */
export function resolveUnauthenticatedRoute(input: {
  pathname: string
  authMode: 'single' | 'invite' | undefined
  authenticated: boolean | undefined
  needsSetup: boolean | undefined
}): RouteDecision {
  const { pathname, authMode, authenticated, needsSetup } = input
  if (authenticated === undefined && authMode === undefined) return { kind: 'loading' }
  if (needsSetup) {
    if (pathname === '/setup' || pathname.startsWith('/setup/')) return { kind: 'allow' }
    return { kind: 'redirect-setup', to: '/setup' }
  }
  if (authMode === 'invite' && authenticated === false) {
    if (pathname === '/login' || pathname.startsWith('/login/')) return { kind: 'allow' }
    if (pathname === '/register' || pathname.startsWith('/register/')) return { kind: 'allow' }
    if (pathname === '/reset-password' || pathname.startsWith('/reset-password/')) return { kind: 'allow' }
    if (pathname === '/setup' || pathname.startsWith('/setup/')) return { kind: 'allow' }
    return { kind: 'redirect-login', to: '/login' }
  }
  return { kind: 'allow' }
}

/** Count admins in a user list (for last-admin guard copy). */
export function countAdmins(users: { role: string }[]): number {
  return users.filter((u) => u.role === 'admin').length
}

/**
 * Whether a role change may proceed client-side.
 * The server is authoritative (400 last_admin_required); this only
 * disables the control with an explanation before the request.
 */
export function canChangeRole(input: {
  actorUserId: string | null | undefined
  target: { user_id: string; role: string }
  nextRole: string
  users: { user_id: string; role: string }[],
}): { ok: boolean; reason: 'self' | 'lastAdmin' | null } {
  if (input.actorUserId && input.target.user_id === input.actorUserId && input.nextRole === input.target.role) {
    return { ok: true, reason: null }
  }
  if (input.target.role === 'admin' && input.nextRole !== 'admin') {
    const admins = countAdmins(input.users)
    if (admins <= 1) return { ok: false, reason: 'lastAdmin' }
  }
  return { ok: true, reason: null }
}

/** Parse ?token= or ?reset_token= from a reset link URL search string. */
export function parseResetToken(search: string): string | null {
  const params = new URLSearchParams(search.startsWith('?') ? search.slice(1) : search)
  return params.get('token') ?? params.get('reset_token')
}

/** Build the full reset URL the admin copies for the account holder. */
export function buildResetUrl(origin: string, token: string): string {
  const base = origin.replace(/\/+$/, '')
  return base + '/reset-password?token=' + encodeURIComponent(token)
}
