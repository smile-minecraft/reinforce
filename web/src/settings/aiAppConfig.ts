import { buildHttpConfig } from './settingsLogic.ts'

/** One AI app the connect flow can target. Order is presentational only. */
export interface AiApp {
  /** Stable id used in i18n keys (`agents.apps.<id>`). */
  id: string
  /** Shown on the app choice card. */
  name: string
  /** How the copied text should look for this app. */
  format: 'json' | 'url'
}

/**
 * Apps offered by the connect flow, in display order.
 *
 * Claude, Cursor and "other" MCP clients read the same JSON shape. ChatGPT
 * takes the bare MCP url (it asks the user to sign in on first use), so its
 * copied text is the url alone.
 */
export const AI_APPS: AiApp[] = [
  { id: 'claude', name: 'Claude', format: 'json' },
  { id: 'chatgpt', name: 'ChatGPT', format: 'url' },
  { id: 'cursor', name: 'Cursor', format: 'json' },
  { id: 'other', name: 'Other', format: 'json' },
]

/** Bare MCP url the server is listening on (no trailing slash handling). */
export function mcpUrl(origin: string): string {
  return `${origin.replace(/\/+$/, '')}/mcp`
}

/**
 * Text to copy for an app, key already filled in when one is needed.
 *
 * Invite mode puts the connection key in the Authorization header inside
 * the JSON (or, for the url-only app, leaves the url bare because that app
 * signs in through the browser instead). Single mode needs no key at all.
 */
export function buildAppConfig(app: AiApp, origin: string, inviteMode: boolean, token?: string): string {
  if (app.format === 'url') return mcpUrl(origin)
  return buildHttpConfig(origin, inviteMode, token)
}

/** Whether this app copy carries the connection key inside the text. */
export function configCarriesKey(app: AiApp, inviteMode: boolean): boolean {
  return inviteMode && app.format === 'json'
}

const PLAN_NAME_SUFFIX: Record<string, string> = {
  readonly: 'read only',
  propose: 'read and propose',
  full: 'same as me',
  custom: 'custom',
}

/**
 * Server rule (validate_agent_token_name): 1-64 ASCII letters, digits,
 * spaces, '.', '_' or '-'. Translated plan labels break it, so the
 * suggested name is built from stable ASCII words only.
 */
export function isValidConnectionName(name: string): boolean {
  const trimmed = name.trim()
  return trimmed.length >= 1 && trimmed.length <= 64 && /^[A-Za-z0-9 ._-]+$/.test(trimmed)
}

/** Suggested connection name, e.g. "ChatGPT - read and propose". */
export function suggestedConnectionName(appName: string, plan: string): string {
  const app = appName.replace(/[^A-Za-z0-9 ._-]/g, '').trim() || 'AI assistant'
  const suffix = PLAN_NAME_SUFFIX[plan] ?? 'custom'
  return `${app} - ${suffix}`.slice(0, 64).trim()
}
