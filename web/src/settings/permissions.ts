import type { AgentPermission, AuthSession, AuthStatus } from '../api/types.ts'

/** Shown in this order; `read` is always on. */
export const AGENT_PERMISSIONS: AgentPermission[] = [
  'read',
  'study',
  'propose',
  'upload',
  'publish',
  'review',
  'run_plugins',
]

export const DEFAULT_PERMISSIONS: AgentPermission[] = ['read', 'study', 'propose', 'upload']

/** Permissions that let an agent change the library without a person. */
export const SENSITIVE_PERMISSIONS: AgentPermission[] = ['publish', 'review', 'run_plugins']

/** Adds or removes one permission and keeps the set consistent. */
export function togglePermission(
  current: AgentPermission[],
  permission: AgentPermission,
): AgentPermission[] {
  if (permission === 'read') return current
  const next = new Set<AgentPermission>(current)
  if (next.has(permission)) {
    next.delete(permission)
    if (permission === 'propose') next.delete('publish')
  } else {
    next.add(permission)
    if (permission === 'publish') next.add('propose')
  }
  next.add('read')
  return AGENT_PERMISSIONS.filter((item) => next.has(item))
}

/** Only the owner may hand these out; the server enforces the same rule. */
export function canGrant(permission: AgentPermission, isOwner: boolean): boolean {
  return isOwner || (permission !== 'review' && permission !== 'run_plugins')
}

export function samePermissions(a: AgentPermission[], b: AgentPermission[]): boolean {
  return a.length === b.length && a.every((item) => b.includes(item))
}

export interface ManageAccess {
  review: boolean
  agents: boolean
  plugins: boolean
}

/** Decides which management pages the navigation shows. */
export function deriveManageAccess(
  status: AuthStatus | undefined,
  session: AuthSession | undefined,
): ManageAccess {
  if (!status) return { review: false, agents: false, plugins: false }
  if (status.auth_mode !== 'invite') return { review: true, agents: true, plugins: true }
  if (!status.authenticated) return { review: false, agents: false, plugins: false }
  const isOwner = status.role === 'owner'
  return {
    // Contributors follow their own proposals on the same page.
    review: isOwner || Boolean(session?.can_review || session?.can_submit_proposals),
    agents: isOwner || Boolean(session?.can_manage_tokens),
    plugins: isOwner,
  }
}

const UNIT = 1024 * 1024

export function bytesToMiB(bytes: number): number {
  return Math.round((bytes / UNIT) * 1000) / 1000
}

export function mibToBytes(mib: number): number {
  return Math.round(mib * UNIT)
}

/** Reads a limit field: empty means "use the manifest value". */
export function parseLimit(
  text: string,
  min: number,
  max: number,
  integer = true,
): { ok: true; value: number | null } | { ok: false } {
  const trimmed = text.trim()
  if (!trimmed) return { ok: true, value: null }
  const value = Number(trimmed)
  if (!Number.isFinite(value) || value < min || value > max) return { ok: false }
  if (integer && !Number.isInteger(value)) return { ok: false }
  return { ok: true, value }
}
