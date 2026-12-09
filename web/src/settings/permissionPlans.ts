import type { CapabilityId } from '../api/types.ts'
import {
  AGENT_PERMISSIONS,
  constrainPermissions,
  effectiveCapabilities,
  grantablePermissions,
  type AgentPermission,
} from './permissions.ts'

/**
 * Plain-language presets for connecting an AI assistant.
 *
 * Each preset names a small, fixed set of agent permissions. The set that
 * actually gets granted is always intersected with what the signed-in
 * account itself may grant, so a preset can never widen access beyond the
 * account holder. "Same as me" is exactly the grantable set.
 */
export type PermissionPlanId = 'readonly' | 'propose' | 'full' | 'custom'

/** Fixed permission set behind each preset (before the account cap applies). */
const PLAN_PERMISSION_SETS: Record<Exclude<PermissionPlanId, 'custom'>, AgentPermission[]> = {
  readonly: ['read'],
  propose: ['read', 'write', 'upload', 'publish'],
  full: [...AGENT_PERMISSIONS],
}

/** The permissions a preset asks for, in canonical order. Custom has none here. */
export function planPermissions(plan: PermissionPlanId): AgentPermission[] {
  if (plan === 'custom') return []
  return AGENT_PERMISSIONS.filter((permission) => PLAN_PERMISSION_SETS[plan].includes(permission))
}

/**
 * Permissions actually granted for a preset: the preset intersected with
 * the capabilities the account holder owns. Constraining here (instead of
 * trusting the UI) keeps "read + submit proposals" from ever including a
 * permission the holder does not have.
 */
export function resolvePlanPermissions(
  caps: readonly CapabilityId[] | null | undefined,
  plan: PermissionPlanId,
): AgentPermission[] {
  if (plan === 'custom') return []
  return constrainPermissions(caps, planPermissions(plan))
}

/** Capabilities a granted permission set effectively receives for this account. */
export function planCapabilities(
  caps: readonly CapabilityId[] | null | undefined,
  plan: PermissionPlanId,
): CapabilityId[] {
  return effectiveCapabilities(caps, resolvePlanPermissions(caps, plan))
}

/** Effective capabilities for an explicitly chosen (custom) permission set. */
export function customCapabilities(
  caps: readonly CapabilityId[] | null | undefined,
  permissions: readonly AgentPermission[],
): CapabilityId[] {
  return effectiveCapabilities(caps, constrainPermissions(caps, [...permissions]))
}

/**
 * Whether a permission set matches a preset exactly (after the account cap).
 * "-full" is checked against the grantable set, so it stays true for every
 * account whatever its role is.
 */
export function matchesPlan(
  caps: readonly CapabilityId[] | null | undefined,
  permissions: readonly AgentPermission[],
  plan: PermissionPlanId,
): boolean {
  if (plan === 'custom') return false
  const expected = resolvePlanPermissions(caps, plan)
  const actual = constrainPermissions(caps, [...permissions])
  return expected.length === actual.length && expected.every((item) => actual.includes(item))
}

/** The preset a permission set corresponds to, or "custom" when none fits. */
export function detectPlan(
  caps: readonly CapabilityId[] | null | undefined,
  permissions: readonly AgentPermission[],
): PermissionPlanId {
  for (const plan of ['readonly', 'propose', 'full'] as const) {
    if (matchesPlan(caps, permissions, plan)) return plan
  }
  return 'custom'
}

/** Every permission the account may grant — the "same as me" set. */
export function sameAsMePermissions(
  caps: readonly CapabilityId[] | null | undefined,
): AgentPermission[] {
  return grantablePermissions(caps)
}
