import type { TFunction } from 'i18next'
import type { CapabilityId } from '../api/types.ts'

/**
 * Agent permissions and the session capability each one maps to.
 *
 * The server grants a token permission only when the owning account
 * holds the matching capability, and rejects creation when the token
 * asks for more than the owner (400 ungrantable_agent_permission).
 * read is the baseline every authenticated account holds.
 */
export type AgentPermission =
  | 'read'
  | 'write'
  | 'upload'
  | 'export'
  | 'edit_note_view_settings'
  | 'review'
  | 'manage_topics'
  | 'admin'

export const AGENT_PERMISSIONS: AgentPermission[] = [
  'read',
  'write',
  'upload',
  'export',
  'edit_note_view_settings',
  'review',
  'manage_topics',
  'admin',
]

export const PERMISSION_CAPABILITY: Record<AgentPermission, CapabilityId> = {
  read: 'read',
  write: 'submit',
  upload: 'submit',
  export: 'export',
  edit_note_view_settings: 'edit_note_views',
  review: 'review',
  manage_topics: 'manage_topics',
  admin: 'admin',
}

export function canGrantPermission(
  caps: readonly CapabilityId[] | null | undefined,
  permission: AgentPermission,
): boolean {
  if (!caps) return false
  return caps.includes(PERMISSION_CAPABILITY[permission])
}

export function grantablePermissions(
  caps: readonly CapabilityId[] | null | undefined,
): AgentPermission[] {
  return AGENT_PERMISSIONS.filter((permission) => canGrantPermission(caps, permission))
}

export function effectiveCapabilities(
  ownerCaps: readonly CapabilityId[] | null | undefined,
  permissions: readonly AgentPermission[],
): CapabilityId[] {
  const caps = new Set<CapabilityId>(ownerCaps ?? [])
  caps.add('read')
  const allowed = new Set<CapabilityId>()
  for (const permission of permissions) {
    const capability = PERMISSION_CAPABILITY[permission]
    if (caps.has(capability)) allowed.add(capability)
  }
  allowed.add('read')
  return Array.from(allowed)
}

export function isFullPermissionSet(
  ownerCaps: readonly CapabilityId[] | null | undefined,
  permissions: readonly AgentPermission[],
): boolean {
  const grantable = grantablePermissions(ownerCaps)
  if (grantable.length === 0) return false
  const selected = new Set<AgentPermission>(permissions)
  return grantable.every((permission) => selected.has(permission))
}

export function constrainPermissions(
  caps: readonly CapabilityId[] | null | undefined,
  permissions: readonly AgentPermission[],
): AgentPermission[] {
  const selected = new Set<AgentPermission>(permissions)
  return AGENT_PERMISSIONS.filter(
    (permission) => selected.has(permission) && canGrantPermission(caps, permission),
  )
}

export function permissionLabelKey(permission: AgentPermission): string {
  return 'agents.permissions.' + permission
}

export function formatCapabilityList(caps: readonly CapabilityId[], t: TFunction): string {
  return caps.map((cap) => t('agents.caps.' + cap)).join(', ')
}

