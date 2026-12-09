import type { TFunction } from 'i18next'
import type { AgentPermission, CapabilityId } from '../api/types.ts'

/**
 * Agent permissions a connection may carry and the session capabilities
 * each one unlocks.
 *
 * The eight names mirror AgentPermission in
 * crates/reinforce-core/src/db/auth.rs. What a checked permission
 * unlocks is the token ceiling in permission_caps
 * (crates/reinforce-core/src/db/access.rs): the union over the checked
 * permissions, intersected with the live account role.
 *
 * A permission may be granted only when the owning account holds the
 * permission's primary capability (can_grant_agent_permissions):
 * read -> read_public, write -> write_own, upload -> upload,
 * publish -> publish, comment -> comment, study -> study,
 * review -> review, admin -> admin.
 */
export type { AgentPermission }

export const AGENT_PERMISSIONS: AgentPermission[] = [
  'read',
  'write',
  'upload',
  'publish',
  'comment',
  'study',
  'review',
  'admin',
]

/** The primary capability an account must hold to grant each permission. */
export const PERMISSION_CAPABILITY: Record<AgentPermission, CapabilityId> = {
  read: 'read_public',
  write: 'write_own',
  upload: 'upload',
  publish: 'publish',
  comment: 'comment',
  study: 'study',
  review: 'review',
  admin: 'admin',
}

/** Every capability a checked permission unlocks (permission_caps). */
export const PERMISSION_CAPABILITIES: Record<AgentPermission, CapabilityId[]> = {
  read: ['read_public', 'read_own'],
  write: ['write_own', 'edit_public_own', 'edit_public_any'],
  upload: ['upload'],
  publish: ['publish', 'withdraw'],
  comment: ['comment', 'resolve_comment_any'],
  study: ['study'],
  review: ['review', 'verify'],
  admin: ['admin', 'delete_public', 'revert_revision'],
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
  const owned = new Set<CapabilityId>(ownerCaps ?? [])
  const allowed = new Set<CapabilityId>()
  for (const permission of permissions) {
    // A permission only counts when it may be granted (the server's
    // ceiling check); its unlocked capabilities are then also bounded
    // by the account's live role caps.
    if (!owned.has(PERMISSION_CAPABILITY[permission])) continue
    for (const capability of PERMISSION_CAPABILITIES[permission]) {
      if (owned.has(capability)) allowed.add(capability)
    }
  }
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

/**
 * Server: validate_permissions requires `read` in every set and refuses
 * `publish` without `write`. `read` is therefore always held and cannot be
 * cleared.
 */
export function isRequiredPermission(permission: AgentPermission): boolean {
  return permission === 'read'
}

/**
 * Toggle one permission while keeping the set acceptable to the server:
 * `read` stays on, checking `publish` also checks `write`, and clearing
 * `write` also clears `publish`.
 */
export function togglePermission(
  caps: readonly CapabilityId[] | null | undefined,
  permissions: readonly AgentPermission[],
  permission: AgentPermission,
): AgentPermission[] {
  if (isRequiredPermission(permission)) return constrainPermissions(caps, ['read', ...permissions])
  const next = new Set<AgentPermission>(permissions)
  next.add('read')
  if (next.has(permission)) {
    next.delete(permission)
    if (permission === 'write') next.delete('publish')
  } else {
    next.add(permission)
    if (permission === 'publish') next.add('write')
  }
  return constrainPermissions(caps, [...next])
}

const PERMISSION_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissions.read',
  write: 'agents.permissions.write',
  upload: 'agents.permissions.upload',
  publish: 'agents.permissions.publish',
  comment: 'agents.permissions.comment',
  study: 'agents.permissions.study',
  review: 'agents.permissions.review',
  admin: 'agents.permissions.admin',
}

const CAP_KEYS: Record<CapabilityId, string> = {
  read_public: 'agents.caps.read_public',
  read_own: 'agents.caps.read_own',
  write_own: 'agents.caps.write_own',
  publish: 'agents.caps.publish',
  withdraw: 'agents.caps.withdraw',
  edit_public_own: 'agents.caps.edit_public_own',
  edit_public_any: 'agents.caps.edit_public_any',
  review: 'agents.caps.review',
  verify: 'agents.caps.verify',
  comment: 'agents.caps.comment',
  resolve_comment_any: 'agents.caps.resolve_comment_any',
  delete_public: 'agents.caps.delete_public',
  revert_revision: 'agents.caps.revert_revision',
  admin: 'agents.caps.admin',
  upload: 'agents.caps.upload',
  study: 'agents.caps.study',
}

export function permissionLabelKey(permission: AgentPermission): string {
  return PERMISSION_KEYS[permission]
}

const PERMISSION_HINT_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissionHints.read',
  write: 'agents.permissionHints.write',
  upload: 'agents.permissionHints.upload',
  publish: 'agents.permissionHints.publish',
  comment: 'agents.permissionHints.comment',
  study: 'agents.permissionHints.study',
  review: 'agents.permissionHints.review',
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

