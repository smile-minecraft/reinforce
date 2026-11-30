import type {
  AssignableRole,
  ScopeGrantSpec,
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

export function defaultInviteForm(): InviteFormState {
  return {
    role: 'member',
    expiresInSecs: 86_400,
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
  'member',
  'contributor',
  'reviewer',
  'owner',
]

export const GRANT_ROLES: AssignableRole[] = ['member', 'contributor', 'reviewer']

export function validateInviteForm(form: InviteFormState): string | null {
  if (!Number.isInteger(form.expiresInSecs) || form.expiresInSecs < 60 || form.expiresInSecs > 2_592_000) {
    return 'expires_in_secs'
  }
  if (!ASSIGNABLE_ROLES.includes(form.role)) return 'role'
  if (form.grants.some((grant) => grant.scope_kind !== 'subject_group' || !grant.scope_id.trim() || !GRANT_ROLES.includes(grant.role))) {
    return 'grants'
  }
  return null
}

export function buildInviteRequest(form: InviteFormState) {
  const note = form.note.trim()
  return {
    role: form.role,
    expires_in_secs: form.expiresInSecs,
    grants: form.grants.map((grant) => ({
      scope_kind: 'subject_group' as const,
      scope_id: grant.scope_id.trim(),
      role: grant.role,
    })),
    ...(note ? { note } : {}),
  }
}

export interface UserFormState {
  role: UserRole
  disabled: boolean
  grants: ScopeGrantSpec[]
}

export function toUserForm(user: {
  role: UserRole
  disabled_at: string | null
  grants: Array<{ scope_kind: 'subject_group' | 'subject'; scope_id: string; role: AssignableRole }>
}): UserFormState {
  return {
    role: user.role,
    disabled: Boolean(user.disabled_at),
    grants: user.grants
      .filter((grant) => grant.scope_kind === 'subject_group')
      .map((grant) => ({
        scope_kind: grant.scope_kind,
        scope_id: grant.scope_id,
        role: grant.role,
      })),
  }
}

export function buildUserRequest(form: UserFormState) {
  return {
    role: form.role,
    disabled: form.disabled,
    grants: form.grants.map((grant) => ({
      scope_kind: 'subject_group' as const,
      scope_id: grant.scope_id.trim(),
      role: grant.role,
    })),
  }
}

export function validateUserForm(form: UserFormState): string | null {
  if (!USER_ROLES.includes(form.role)) return 'role'
  if (
    form.grants.some(
      (grant) =>
        grant.scope_kind !== 'subject_group' ||
        !grant.scope_id.trim() ||
        !GRANT_ROLES.includes(grant.role),
    )
  ) {
    return 'grants'
  }
  return null
}

export function findGroupName(
  groups: SubjectGroupOption[],
  id: string,
): string {
  return groups.find((group) => group.id === id)?.name ?? id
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
