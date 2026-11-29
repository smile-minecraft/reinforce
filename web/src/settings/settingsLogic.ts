import type { AuthStatus } from '../api/types.ts'

/** Placeholder shown wherever a real agent token would go in a config sample. */
export const AGENT_TOKEN_PLACEHOLDER = '<agent-token>'

export interface SettingsAccess {
  /** The caller may use owner-only settings. */
  isOwner: boolean
  /** Named agent tokens exist only in invite mode. */
  isInviteMode: boolean
  /** Owner in invite mode: may create, list and revoke agent tokens. */
  canManageTokens: boolean
}

/**
 * Derives what the settings page may show from `/api/auth/status`. Single mode
 * has no login wall and the server treats every caller as the owner.
 */
export function deriveSettingsAccess(status: AuthStatus | undefined): SettingsAccess {
  if (!status) return { isOwner: false, isInviteMode: false, canManageTokens: false }
  const isInviteMode = status.auth_mode === 'invite'
  const isOwner = isInviteMode
    ? status.authenticated && status.role === 'owner'
    : status.role === 'owner' || status.role === null
  return { isOwner, isInviteMode, canManageTokens: isInviteMode && isOwner }
}

/** Local stdio client configuration for `reinforce mcp`. */
export function buildStdioConfig(): string {
  return JSON.stringify(
    {
      mcpServers: {
        reinforce: {
          command: '/usr/local/bin/reinforce',
          args: [
            'mcp',
            '--db',
            '/path/to/reinforce.db',
            '--blobs',
            '/path/to/blobs',
            '--agent-name',
            'claude',
          ],
        },
      },
    },
    null,
    2,
  )
}

/**
 * Remote Streamable HTTP configuration. Invite mode authorizes each call with a
 * bearer agent token; single mode accepts loopback callers without one.
 */
export function buildHttpConfig(origin: string, inviteMode: boolean, token?: string): string {
  const url = `${origin.replace(/\/+$/, '')}/mcp`
  const server: { url: string; headers?: Record<string, string> } = { url }
  if (inviteMode) {
    server.headers = { Authorization: `Bearer ${token || AGENT_TOKEN_PLACEHOLDER}` }
  }
  return JSON.stringify({ mcpServers: { reinforce: server } }, null, 2)
}
