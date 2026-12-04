import type {
  AssignableRole,
  ScopeGrantSpec,
  ScopeKind,
  UserRole,
} from '../api/types.ts'

export interface SubjectGroupOption {
  id: string
  name: string
}

export interface InviteFormState {
  role: AssignableRole
  expiresInSecs: number
  note: string
  grants: ScopeGrantSpec[]
}

export interface AccessRouteState {
  canManage: boolean
  inviteMode: boolean
  authenticated: boolean
}

/** Mirrors the server's `require_system_admin`: only an interactive owner session. */
export function canManageAccess(
  authMode: 'single' | 'invite' | undefined,
  authenticated: boolean | undefined,
  role: string | null | undefined,
): boolean {
  return authMode === 'invite' && authenticated === true && role === 'owner'
}

export function deriveAccessRoute(
  authMode: 'single' | 'invite' | undefined,
  authenticated: boolean | undefined,
  role: string | null | undefined,
): AccessRouteState {
  return {
    canManage: canManageAccess(authMode, authenticated, role),
    inviteMode: authMode === 'invite',
    authenticated: authenticated === true,
  }
}

/** Lifetimes the invite form offers; the server accepts any 60 - 2_592_000 seconds. */
export const INVITE_DURATIONS = [
  { days: 1, secs: 86_400 },
  { days: 7, secs: 604_800 },
  { days: 30, secs: 2_592_000 },
] as const

export const MIN_INVITE_SECS = 60
export const MAX_INVITE_SECS = 2_592_000
export const DEFAULT_INVITE_SECS = 604_800

export function defaultInviteForm(): InviteFormState {
  return {
    role: 'member',
    expiresInSecs: DEFAULT_INVITE_SECS,
    note: '',
    grants: [],
  }
}

export const ASSIGNABLE_ROLES: AssignableRole[] = [
  'member',
  'contributor',
  'reviewer',
]

export const USER_ROLES: UserRole[] = [
  'none',
  'member',
  'contributor',
  'reviewer',
  'owner',
]

export const GRANT_ROLES: AssignableRole[] = ['member', 'contributor', 'reviewer']

/**
 * Scope a grant may target: a subject group (folder, inherited by its
 * descendants) or a single subject name. The server only checks that a group
 * exists; a subject name is taken as given.
 */
export const GRANT_SCOPE_KINDS: ScopeKind[] = ['subject_group', 'subject']

export function isAssignableRole(role: string): role is AssignableRole {
  return (ASSIGNABLE_ROLES as string[]).includes(role)
}

function isGrantRole(role: string): role is AssignableRole {
  return (GRANT_ROLES as string[]).includes(role)
}

function isScopeKind(kind: string): kind is ScopeKind {
  return (GRANT_SCOPE_KINDS as string[]).includes(kind)
}

/** A grant is valid when its scope kind, scope target and role are all usable. */
function invalidGrant(grant: ScopeGrantSpec): boolean {
  return (
    !isScopeKind(grant.scope_kind) ||
    !isGrantRole(grant.role) ||
    grant.scope_id.trim().length === 0
  )
}

function buildGrantSpecs(grants: ScopeGrantSpec[]): ScopeGrantSpec[] {
  return grants.map((grant) => ({
    scope_kind: grant.scope_kind,
    scope_id: grant.scope_id.trim(),
    role: grant.role,
  }))
}

export function validateInviteForm(form: InviteFormState): string | null {
  if (
    !Number.isInteger(form.expiresInSecs) ||
    form.expiresInSecs < MIN_INVITE_SECS ||
    form.expiresInSecs > MAX_INVITE_SECS
  ) {
    return 'expires_in_secs'
  }
  if (!isAssignableRole(form.role)) return 'role'
  if (form.grants.some(invalidGrant)) return 'grants'
  return null
}

export function buildInviteRequest(form: InviteFormState) {
  const note = form.note.trim()
  return {
    role: form.role,
    expires_in_secs: form.expiresInSecs,
    grants: buildGrantSpecs(form.grants),
    ...(note ? { note } : {}),
  }
}

export interface UserFormState {
  role: UserRole
  disabled: boolean
  grants: ScopeGrantSpec[]
}

/**
 * The server replaces every grant on save, so the form has to carry all of
 * them: dropping one kind would delete that access on the next edit.
 */
export function toUserForm(user: {
  role: UserRole
  disabled_at: string | null
  grants: Array<{ scope_kind: ScopeKind; scope_id: string; role: AssignableRole }>
}): UserFormState {
  return {
    role: user.role,
    disabled: Boolean(user.disabled_at),
    grants: buildGrantSpecs(user.grants),
  }
}

export function buildUserRequest(form: UserFormState) {
  return {
    role: form.role,
    disabled: form.disabled,
    grants: buildGrantSpecs(form.grants),
  }
}

export function validateUserForm(form: UserFormState): string | null {
  if (!USER_ROLES.includes(form.role)) return 'role'
  if (form.grants.some(invalidGrant)) return 'grants'
  return null
}

export function findGroupName(
  groups: SubjectGroupOption[],
  id: string,
): string {
  return groups.find((group) => group.id === id)?.name ?? id
}

/** What a grant points at: a group's name, or the subject name itself. */
export function grantTargetName(
  groups: SubjectGroupOption[],
  grant: { scope_kind: ScopeKind; scope_id: string },
): string {
  return grant.scope_kind === 'subject_group'
    ? findGroupName(groups, grant.scope_id)
    : grant.scope_id
}

/**
 * One `<select>` offers both scopes, so a value carries its kind. Group ids are
 * uuids, but a subject name may itself contain a colon, which is why only the
 * first separator splits the value.
 */
export function scopeSelectValue(grant: {
  scope_kind: ScopeKind
  scope_id: string
}): string {
  return `${grant.scope_kind}:${grant.scope_id}`
}

export function parseScopeSelectValue(value: string): {
  scope_kind: ScopeKind
  scope_id: string
} {
  const separator = value.indexOf(':')
  if (separator === -1) return { scope_kind: 'subject', scope_id: value }
  const kind = value.slice(0, separator)
  return {
    scope_kind: isScopeKind(kind) ? kind : 'subject',
    scope_id: value.slice(separator + 1),
  }
}

/**
 * Registration link for an invite code. The router has no basename, so the
 * path is root-relative under the app's base URL.
 */
export function inviteRegisterUrl(
  origin: string,
  baseUrl: string,
  code: string,
): string {
  const base = baseUrl.endsWith('/') ? baseUrl : `${baseUrl}/`
  return `${origin}${base}login?invite=${encodeURIComponent(code)}`
}

export function validatePasswordForm(
  currentPassword: string,
  newPassword: string,
  confirmation: string,
): 'current' | 'new' | 'confirm' | null {
  if (!currentPassword) return 'current'
  const bytes = new TextEncoder().encode(newPassword).length
  if (bytes < 8 || bytes > 256) return 'new'
  if (newPassword !== confirmation) return 'confirm'
  return null
}
