import type {
  AssignableRole,
  CapabilityId,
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
}

export interface AccessRouteState {
  canManage: boolean
  inviteMode: boolean
  authenticated: boolean
}

/** Mirrors the server: can_manage_system, i.e. the admin capability from GET /api/auth/session. */
export function canManageAccess(
  caps: readonly CapabilityId[] | null | undefined,
): boolean {
  return Boolean(caps?.includes('admin'))
}

export function deriveAccessRoute(
  authMode: 'single' | 'invite' | undefined,
  authenticated: boolean | undefined,
  caps: readonly CapabilityId[] | null | undefined,
): AccessRouteState {
  return {
    canManage: canManageAccess(caps),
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
    role: 'user',
    expiresInSecs: DEFAULT_INVITE_SECS,
    note: '',
  }
}

export const ASSIGNABLE_ROLES: AssignableRole[] = [
  'user',
  'contributor',
  'admin',
]

export const USER_ROLES: UserRole[] = [
  'user',
  'contributor',
  'admin',
]

export function isAssignableRole(role: string): role is AssignableRole {
  return (ASSIGNABLE_ROLES as string[]).includes(role)
}

export function isUserRole(role: string): role is UserRole {
  return (USER_ROLES as string[]).includes(role)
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
  return null
}

export function buildInviteRequest(form: InviteFormState) {
  const note = form.note.trim()
  return {
    role: form.role,
    expires_in_secs: form.expiresInSecs,
    ...(note ? { note } : {}),
  }
}

export interface UserFormState {
  role: UserRole
  disabled: boolean
}

export function toUserForm(user: { role: UserRole; disabled_at: string | null }): UserFormState {
  return { role: user.role, disabled: Boolean(user.disabled_at) }
}

export function buildUserRequest(form: UserFormState) {
  return {
    role: form.role,
    disabled: form.disabled,
  }
}

export function validateUserForm(form: UserFormState): string | null {
  if (!USER_ROLES.includes(form.role)) return 'role'
  return null
}

export function findGroupName(
  groups: SubjectGroupOption[],
  id: string,
): string {
  return groups.find((group) => group.id === id)?.name ?? id
}

/** @deprecated Subject grants are retired; roles are site-wide. Kept for old imports. */
export function grantTargetName(
  groups: SubjectGroupOption[],
  grant: { scope_kind: string; scope_id: string },
): string {
  return grant.scope_kind === 'subject_group'
    ? findGroupName(groups, grant.scope_id)
    : grant.scope_id
}

export function scopeSelectValue(grant: {
  scope_kind: string
  scope_id: string
}): string {
  return grant.scope_kind + ':' + grant.scope_id
}

export function parseScopeSelectValue(value: string): {
  scope_kind: 'subject_group' | 'subject'
  scope_id: string
} {
  const separator = value.indexOf(':')
  if (separator === -1) return { scope_kind: 'subject', scope_id: value }
  const kind = value.slice(0, separator)
  return {
    scope_kind: kind === 'subject_group' ? 'subject_group' : 'subject',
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
