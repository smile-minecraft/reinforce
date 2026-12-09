import type { AgentPermission, CapabilityId, OAuthGrant } from '../api/types.ts'
import type { AgentTokenSummary } from '../api/types.ts'
import { isFullPermissionSet } from './permissions.ts'
import { detectPlan, type PermissionPlanId } from './permissionPlans.ts'

/** One row of the merged "connected AI" list, whatever issued the access. */
export interface ConnectedAiEntry {
  /** Stable row key: "token:<id>" or "grant:<id>". */
  id: string
  kind: 'token' | 'oauth'
  name: string
  /** Raw permission names the server reported (oauth scopes may be wider). */
  permissions: AgentPermission[]
  /** Capabilities the access effectively receives for the account holder. */
  effectiveCaps: CapabilityId[]
  createdAt: string | null
  lastUsedAt: string | null
  revokedAt: string | null
  /** Whether the plain-language preset matches this access exactly. */
  plan: PermissionPlanId
  /** Whether this entry carries the owner's full grantable set. */
  fullAccess: boolean
}

const PLAN_LIKE_AGENT_PERMISSIONS: AgentPermission[] = [
  'read',
  'write',
  'upload',
  'export',
  'edit_note_view_settings',
  'review',
  'manage_topics',
  'admin',
]

function asAgentPermissions(values: readonly string[]): AgentPermission[] {
  return PLAN_LIKE_AGENT_PERMISSIONS.filter((permission) => values.includes(permission))
}

function timestampValue(value: string | null | undefined): number {
  if (!value) return 0
  const millis = Date.parse(value)
  return Number.isNaN(millis) ? 0 : millis
}

/**
 * Merges agent tokens and OAuth grants into one list, freshest-used first.
 *
 * Only live connections are listed. The server keeps revoked grants as
 * audit rows (they gain `revoked_at`); those stay out of this list and
 * remain visible to admins under the advanced OAuth settings.
 */
export function mergeConnectedAi(input: {
  tokens: readonly AgentTokenSummary[]
  grants: readonly OAuthGrant[]
  caps: readonly CapabilityId[] | null | undefined
  unnamedTokenName: string
  unnamedGrantName: string
}): ConnectedAiEntry[] {
  const { tokens, grants, caps } = input
  const entries: ConnectedAiEntry[] = []

  for (const token of tokens) {
    const permissions = asAgentPermissions(token.permissions)
    entries.push({
      id: `token:${token.id}`,
      kind: 'token',
      name: token.name?.trim() ? token.name : input.unnamedTokenName,
      permissions,
      effectiveCaps: token.effective_caps ? [...token.effective_caps] : [],
      createdAt: token.created_at ?? null,
      lastUsedAt: token.last_used_at ?? null,
      revokedAt: null,
      plan: detectPlan(caps, permissions),
      fullAccess: isFullPermissionSet(caps, permissions),
    })
  }

  for (const grant of grants) {
    if (grant.revoked_at) continue
    const permissions = asAgentPermissions(grant.permissions)
    entries.push({
      id: `grant:${grant.id}`,
      kind: 'oauth',
      name: grant.client_name?.trim() ? grant.client_name : input.unnamedGrantName,
      permissions,
      effectiveCaps: [],
      createdAt: grant.created_at ?? null,
      lastUsedAt: grant.last_used_at ?? null,
      revokedAt: grant.revoked_at ?? null,
      plan: detectPlan(caps, permissions),
      fullAccess: isFullPermissionSet(caps, permissions),
    })
  }

  return entries.sort((a, b) => {
    const byLastUsed = timestampValue(b.lastUsedAt) - timestampValue(a.lastUsedAt)
    if (byLastUsed !== 0) return byLastUsed
    const byCreated = timestampValue(b.createdAt) - timestampValue(a.createdAt)
    if (byCreated !== 0) return byCreated
    return a.name.localeCompare(b.name)
  })
}
