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

const PERMISSION_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissions.read',
  write: 'agents.permissions.write',
  upload: 'agents.permissions.upload',
  export: 'agents.permissions.export',
  edit_note_view_settings: 'agents.permissions.edit_note_view_settings',
  review: 'agents.permissions.review',
  manage_topics: 'agents.permissions.manage_topics',
  admin: 'agents.permissions.admin',
}

const CAP_KEYS: Record<CapabilityId, string> = {
  read: 'agents.caps.read',
  submit: 'agents.caps.submit',
  review: 'agents.caps.review',
  export: 'agents.caps.export',
  manage_topics: 'agents.caps.manage_topics',
  edit_note_views: 'agents.caps.edit_note_views',
  admin: 'agents.caps.admin',
  manage_users: 'agents.caps.manage_users',
}

export function permissionLabelKey(permission: AgentPermission): string {
  return PERMISSION_KEYS[permission]
}

const PERMISSION_HINT_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissionHints.read',
  write: 'agents.permissionHints.write',
  upload: 'agents.permissionHints.upload',
  export: 'agents.permissionHints.export',
  edit_note_view_settings: 'agents.permissionHints.edit_note_view_settings',
  review: 'agents.permissionHints.review',
  manage_topics: 'agents.permissionHints.manage_topics',
  admin: 'agents.permissionHints.admin',
}

export function permissionHintKey(permission: AgentPermission): string {
  return PERMISSION_HINT_KEYS[permission]
}

export function capabilityLabelKey(cap: CapabilityId): string {
  return CAP_KEYS[cap]
}

export function formatCapabilityList(caps: readonly CapabilityId[], t: TFunction): string {
  return caps.map((cap) => t(CAP_KEYS[cap])).join(', ')
}

