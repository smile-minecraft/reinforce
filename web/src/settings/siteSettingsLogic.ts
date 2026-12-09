import type { CapabilityId } from '../api/types.ts'

export const SITE_NAME_MAX_LENGTH = 60

export interface SiteSettingsAccess {
  /** Invite mode with the admin cap. Single mode treats every caller as admin. */
  isAdmin: boolean
  isInviteMode: boolean
}

/**
 * Who may open the site settings page. Mirrors the server gate: invite mode
 * needs the admin capability; single mode has no login wall.
 */
export function deriveSiteSettingsAccess(
  status: { auth_mode: 'single' | 'invite'; authenticated: boolean } | undefined,
  caps: readonly CapabilityId[] | null | undefined,
): SiteSettingsAccess {
  if (!status) return { isAdmin: false, isInviteMode: false }
  const isInviteMode = status.auth_mode === 'invite'
  const isAdmin = isInviteMode
    ? status.authenticated && Boolean(caps?.includes('admin'))
    : true
  return { isAdmin, isInviteMode }
}

/** The PUT body field for a draft input: blank clears to the default. */
export function siteNameRequestValue(draft: string): string | null {
  const trimmed = draft.trim()
  return trimmed ? trimmed : null
}
